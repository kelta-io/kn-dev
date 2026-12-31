//! The request pipeline and the seam to the adapter (spec p1/10 → Request pipeline).
//!
//! [`Edge::decide`] runs steps 1–14 for one request head and answers a [`Decision`]: hand the
//! request to the health router, write a [`Reply`], or forward under a [`ForwardPlan`]. The
//! first step that answers ends the request (`tests::order_is_fixed`). Every reply gets step 14:
//! the route's response-header profile (the `api` profile before a route matched), the CORS
//! headers once step 8 allowed an origin, `X-Request-Id`, and `Connection: close` while
//! draining or after a framing refusal. A forwarded request carries the same edits for its
//! response in [`ForwardPlan::response`].
//!
//! This module has no Pingora type: the adapter turns its session into a [`RequestHead`], acts
//! on the [`Decision`], calls [`Edge::on_upstream_response`] when the upstream answers and
//! [`Edge::failure_reply`] when the transport fails.

use std::collections::HashSet;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH,
    CONTENT_TYPE, COOKIE, HOST, HeaderName, ORIGIN, PRAGMA, USER_AGENT,
};
use http::{HeaderMap, HeaderValue, StatusCode, Version};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantId;
use kn_nats::config::ConfigDispatcher;
use kn_routes::{Auth, Base, Cors, Handler, Kind, Method, Route, Service, Target};
use kn_service::assertion::{Binding, web_enrollment};
use kn_service::{REQUEST_ID_HEADER, RequestId};
use kn_settings::{CONFIG_NAMES, HttpLayers, Settings};
use tracing::Instrument as _;
use uuid::Uuid;

use crate::admission::{self, Allowance, Answer as RateAnswer, PreauthRequest, RateAdmission, TenantRequest};
use crate::assertion::{AMR_APP, AMR_OIDC, AMR_PAT, Claims, Credential, Signer};
use crate::audit::coalesce::Denial;
use crate::audit::reporter::{ReportLimits, Reporter};
use crate::authz::{EDGE_ROUTE_POLICIES, Policies, PolicyError};
use crate::bootstrap::{EdgeConfig, IssuerBase, ProxyProtocol, PublicScheme, Upstreams};
use crate::client_ip::{self, Cidr};
use crate::clients::{CallError, CoreApi, CoreClient, IdentityClient, KeySource};
use crate::cors::{self, CorsOutcome};
use crate::credential::Offered;
use crate::errors::{self, EdgeError, answers_json_api, is_api_target, render};
use crate::guest::{self, Budget, GuestDebit, GuestLedger, GuestSlot, GuestSlots, LedgerAnswer};
use crate::headers::{self, DEFAULT_PROFILE};
use crate::hosts::{CUSTOM_HOSTS, CustomHost, HostRegistry};
use crate::jwks::Jwks;
use crate::jwt::{self, AuthMethod, Expected, Refusal};
pub use crate::limits::UpstreamTimeouts;
use crate::metrics::{
    DELEGATED_ACTOR_INACTIVE, DELEGATED_SUBJECT_INACTIVE, MODULE_ROUTE_LABEL, PRM_NOT_FOUND, PRM_OK, metrics,
};
use crate::pat::{self, Pats};
use crate::principal::{BindingRefusal, PLATFORM_ADMINS, PROFILE_SYSTEM_PERMISSIONS, Principal, Principals};
use crate::registry::{self, CompiledRoute, CompiledTable, EDGE_ROUTES, Found, RouteRegistry};
use crate::resource;
use crate::revocation::Revocations;
use crate::routing::{self, Scope};
use crate::settings::{
    self, BODY_READ_IDLE_TIMEOUT, CLOCK_SKEW, EdgeSettings, HEADER_READ_TIMEOUT, INTERNAL_CALL_TIMEOUT,
    JWKS_MIN_REFRESH, KEEPALIVE_TIMEOUT, MAX_CONNECTIONS, MAX_HEADER_BYTES, MAX_TARGET_BYTES, PROXY_HEADER_TIMEOUT,
    REVOCATION_MAX_STALE, UPSTREAM_IDLE_TIMEOUT, Values, WRITE_IDLE_TIMEOUT,
};
use crate::tenant::{Learned, TENANTS, TenantDoc, Tenants};
use crate::tenant_policies::{GuestGate, ModuleRoutes};
use crate::tls::{Certificates, TlsSettings};
use crate::trace::ClientTrace;
use crate::upgrade::{self, UpgradeRefusal};
use crate::usage::ApiCalls;
use crate::{audit, forward, framing, health, limits, strip, trace};
use kn_rate::Surface;

const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const X_FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const X_FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");
const TRACESTATE: HeaderName = HeaderName::from_static("tracestate");
const KN_ASSERTION: HeaderName = HeaderName::from_static(kn_service::assertion::HEADER);

/// One request head, as the adapter read it.
#[derive(Clone)]
pub struct RequestHead {
    /// The method token as sent.
    pub method: String,
    /// The request target, byte for byte.
    pub target: Vec<u8>,
    /// The HTTP version.
    pub version: Version,
    /// The client's headers.
    pub headers: HeaderMap,
    /// The socket peer.
    pub peer: SocketAddr,
    /// The PROXY header's source address, when PROXY is `required`.
    pub proxy_source: Option<SocketAddr>,
    /// The body is chunked.
    pub chunked: bool,
    /// `Content-Length`, when the adapter read one.
    pub content_length: Option<u64>,
    /// The connection's normalized SNI on the TLS listener (kn-dev spec p9/10 R22); `None` on
    /// the public listener.
    pub tls_sni: Option<String>,
}

impl fmt::Debug for RequestHead {
    /// Never the header values or the query: a token or a hint may sit in either.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestHead")
            .field("method", &self.method)
            .field("path", &audit::loggable_path(&self.target))
            .field("version", &self.version)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("peer", &self.peer)
            .field("proxy_source", &self.proxy_source)
            .field("chunked", &self.chunked)
            .field("content_length", &self.content_length)
            .field("tls_sni", &self.tls_sni)
            .finish()
    }
}

/// The process phase the adapter reads from `kn_service::Readiness` for each request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Startup tasks still running: every public request but health and info is `503`.
    Starting,
    /// Serving.
    Ready,
    /// SIGTERM received: serving with `Connection: close` on every response.
    Draining,
}

/// An answer the edge writes itself.
#[derive(Clone, Debug)]
pub struct Reply {
    /// The status.
    pub status: StatusCode,
    /// Every header of the answer (step 14 included).
    pub headers: HeaderMap,
    /// The body (empty for `HEAD` and `204`).
    pub body: Bytes,
    /// Close the downstream connection after writing it.
    pub close: bool,
    /// What the request's entry span records (kn-dev spec p5/17 C2); set by the pipeline.
    pub stamp: Box<Stamp>,
}

/// What the edge learned about a request by the time it answered or forwarded it, for its entry
/// span (kn-dev spec p5/17 C2): the matched route's id, the tenant its own route plan resolved,
/// and the user of a bearer token the edge verified for that tenant. Never a header's value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    /// The matched route's id (a module route's derived id), once step 7 matched one.
    pub route: Option<String>,
    /// The routable tenant of the request's path.
    pub tenant: Option<Uuid>,
    /// The user of a credential the edge verified for [`Stamp::tenant`].
    pub user: Option<Uuid>,
    /// The request id the edge set (spec p1/08 C4).
    pub request_id: String,
    /// The metrics route label (`kn_edge_requests_total{route}`): `-` before step 7, one label
    /// for every module route (spec p4/06 C21).
    pub label: String,
}

/// Header edits on a response: `remove` removes, `set` replaces, `append` adds.
///
/// A plan's edits are a template: [`ResponseEdits::for_upstream`] turns them into the edits of
/// one upstream response (its `Kn-*` headers removed, `{scriptHashes}` filled from its
/// `Kn-Script-Hashes`).
#[derive(Clone, Debug, Default)]
pub struct ResponseEdits {
    /// Headers removed from the upstream's: every `Kn-*` one (set by
    /// [`ResponseEdits::for_upstream`]).
    pub remove: Vec<HeaderName>,
    /// Headers that replace the upstream's (the profile, CORS, `X-Request-Id`). A profile value
    /// holding `{scriptHashes}` is here filled with nothing.
    pub set: HeaderMap,
    /// Headers added to the upstream's (`Vary: Origin`).
    pub append: HeaderMap,
    /// The route's response-header profile.
    pub profile: String,
    /// The profile's headers whose value holds `{scriptHashes}`, filled per response ([`crate::headers::Profiles::upstream_templates`]).
    pub upstream_templates: Vec<(HeaderName, String)>,
    /// Whether the profile holds `{scriptHashes}` (else an upstream `Kn-Script-Hashes` warns).
    pub script_hashes: bool,
    /// Keep the upstream's `Access-Control-Allow-Origin`: a `cors: upstream` route (kn-identity's).
    /// On every other route CORS is the edge's own, and an upstream's `Access-Control-Allow-Origin` is removed.
    pub upstream_allow_origin: bool,
}

impl ResponseEdits {
    /// The edits of one upstream response with headers `upstream`: remove its `Kn-*` headers,
    /// and fill `{scriptHashes}` from its `Kn-Script-Hashes` when the profile uses it (else warn,
    /// once per profile, when the upstream sent one).
    pub fn for_upstream(&self, upstream: &HeaderMap) -> Self {
        let mut edits = Self {
            remove: headers::kn_names(upstream),
            set: self.set.clone(),
            append: self.append.clone(),
            profile: self.profile.clone(),
            upstream_templates: Vec::new(),
            script_hashes: self.script_hashes,
            upstream_allow_origin: self.upstream_allow_origin,
        };
        if !self.upstream_allow_origin && upstream.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN) {
            edits.remove.push(ACCESS_CONTROL_ALLOW_ORIGIN);
        }
        if self.profile == kn_routes::module::PUBLIC_MEDIA_PROFILE {
            edits.remove.extend(
                upstream
                    .keys()
                    .filter(|name| name.as_str().starts_with("access-control-") || **name == http::header::SET_COOKIE)
                    .cloned(),
            );
        }
        let hashes = if self.script_hashes {
            headers::script_hashes(&self.profile, upstream)
        } else {
            headers::warn_unused_script_hashes(&self.profile, upstream);
            String::new()
        };
        for (name, template) in &self.upstream_templates {
            if let Ok(value) = HeaderValue::from_str(&headers::fill_script_hashes(template, &hashes)) {
                edits.set.insert(name.clone(), value);
            }
        }
        edits
    }

    /// Applies the edits of a response with headers `headers` ([`ResponseEdits::for_upstream`])
    /// to them.
    pub fn apply(&self, headers: &mut HeaderMap) {
        let edits = self.for_upstream(headers);
        for name in edits.remove.iter().chain(edits.set.keys()) {
            headers.remove(name);
        }
        for (name, value) in &edits.set {
            headers.append(name.clone(), value.clone());
        }
        for (name, value) in &edits.append {
            headers.append(name.clone(), value.clone());
        }
    }

    fn extend(&mut self, set: HeaderMap, append: HeaderMap) {
        for (name, value) in &set {
            self.set.insert(name.clone(), value.clone());
        }
        for (name, value) in &append {
            self.append.append(name.clone(), value.clone());
        }
    }
}

// The pinned Pingora fork's H1/H2 request replay buffer is 64 KiB. Never pre-read a body
// that might exceed that capacity or native forwarding could lose already consumed bytes.
const WEB_ENROLLMENT_REPLAY_BYTES: u64 = web_enrollment::MAX_PROOF_BODY_BYTES;

#[derive(Clone)]
struct PendingWebEnrollment {
    tenant: Uuid,
    user: Uuid,
    binding: Binding,
    client_id: String,
    access_expiry_seconds: i64,
    jti: Secret<String>,
    host_node: Option<Uuid>,
    read_limit: u64,
}

fn identity_json_api(head: &RequestHead) -> bool {
    let mut types = head.headers.get_all(CONTENT_TYPE).iter();
    let mut encodings = head.headers.get_all(CONTENT_ENCODING).iter();
    matches!((types.next(), types.next()), (Some(value), None) if value == "application/vnd.api+json")
        && match (encodings.next(), encodings.next()) {
            (None, None) => true,
            (Some(value), None) => value.to_str().is_ok_and(|value| value.eq_ignore_ascii_case("identity")),
            _ => false,
        }
}

/// How to forward one request.
#[derive(Clone)]
pub struct ForwardPlan {
    /// The matched route.
    pub route_id: String,
    /// Its service (the assertion's `aud`).
    pub service: Service,
    /// `host:port` to connect to.
    pub upstream: String,
    /// The method token.
    pub method: String,
    /// The target to send, byte for byte (the issuer base's path removed for `issuer` routes).
    pub target: Vec<u8>,
    /// Request headers to remove before [`ForwardPlan::set`] applies: the stripped ones, the
    /// client's trace context, and `Authorization`/`Cookie` unless the route forwards them.
    pub remove: Vec<HeaderName>,
    /// Request headers to set: `Kn-Assertion`, `X-Request-Id`, `X-Forwarded-For`,
    /// `X-Forwarded-Proto`, `X-Forwarded-Host`. The adapter adds the edge span's `traceparent`.
    pub set: HeaderMap,
    /// The body limit: a chunked body over it ends with `413` ([`Failure::BodyTooLarge`]).
    pub max_body_bytes: u64,
    /// Upstream timeouts.
    pub timeouts: UpstreamTimeouts,
    /// Every route whose `kind` is not `ws`: strip `Upgrade`, never tunnel, a `101` is `502`.
    pub deny_upgrades: bool,
    /// The method may be retried once on a stale pooled connection.
    pub retry_idempotent: bool,
    /// The edits of the upstream's response (step 14).
    pub response: ResponseEdits,
    /// The request id.
    pub request_id: String,
    /// The resolved tenant.
    pub tenant: Option<Uuid>,
    /// How the credential was verified (the assertion's `amr`), `None` for an anonymous
    /// request: the request log records it (kn-dev spec p5/01 C18).
    pub amr: Option<&'static str>,
    /// The acting principal of a delegated token (the assertion's `act`): the request log
    /// records it beside `amr` `delegated` (kn-dev spec p5/01 C18).
    pub actor: Option<Uuid>,
    /// The entry span's route, tenant and user (kn-dev spec p5/17 C2).
    pub stamp: Stamp,
    /// The resolved client address.
    pub client: IpAddr,
    /// How the edge's span relates to the client's trace context.
    pub trace: ClientTrace,
    /// Close the downstream connection after the response (draining).
    pub close: bool,
    meta_path: String,
    json_api: bool,
    /// A guest request's in-flight slot: the adapter keeps the plan for the whole request, so it
    /// is freed when the request ends.
    _guest_slot: Option<Arc<GuestSlot>>,
    web_enrollment: Option<PendingWebEnrollment>,
}

impl fmt::Debug for ForwardPlan {
    /// Never the assertion or any header value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForwardPlan")
            .field("route_id", &self.route_id)
            .field("service", &self.service)
            .field("upstream", &self.upstream)
            .field("method", &self.method)
            .field("path", &audit::loggable_path(&self.target))
            .field("remove", &self.remove)
            .field("set", &self.set.keys().collect::<Vec<_>>())
            .field("max_body_bytes", &self.max_body_bytes)
            .field("timeouts", &self.timeouts)
            .field("deny_upgrades", &self.deny_upgrades)
            .field("retry_idempotent", &self.retry_idempotent)
            .field("request_id", &self.request_id)
            .field("tenant", &self.tenant)
            .field("amr", &self.amr)
            .field("actor", &self.actor)
            .field("close", &self.close)
            .finish_non_exhaustive()
    }
}

impl ForwardPlan {
    /// The `Kn-Assertion` value (absent on tenantless routes).
    pub fn assertion(&self) -> Option<&str> {
        self.set.get(KN_ASSERTION).and_then(|v| v.to_str().ok())
    }

    /// The exact admitted native browser candidate may pre-read a bounded body. Requests
    /// outside the replay capacity stream normally with the original native assertion.
    pub fn web_enrollment_read_limit(&self) -> Option<u64> {
        self.web_enrollment.as_ref().map(|pending| pending.read_limit)
    }

    /// Applies [`ForwardPlan::remove`] and [`ForwardPlan::set`] to the request headers.
    pub fn apply_request_headers(&self, headers: &mut HeaderMap) {
        for name in &self.remove {
            headers.remove(name);
        }
        for (name, value) in &self.set {
            headers.insert(name.clone(), value.clone());
        }
    }
}

/// What the edge decided for a request head.
#[derive(Debug)]
pub enum Decision {
    /// Spec 01's health and info routes: hand the request to kn-service's health router.
    Health,
    /// Write this answer.
    Reply(Reply),
    /// Forward under this plan.
    Forward(Box<ForwardPlan>),
}

/// What to do with an upstream response head.
#[derive(Debug)]
pub enum UpstreamVerdict {
    /// Pass it on with [`ForwardPlan::response`] applied.
    Pass,
    /// Discard the upstream connection and write this answer instead.
    Refuse(Reply),
}

/// A request Pingora refused before any filter ran (spec p1/10 → Responses → Edge errors). The
/// adapter learns of it in the fork's `early_error_response` hook and answers
/// [`Edge::early_reply`] instead of Pingora's bare response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EarlyRefusal {
    /// The head could not be parsed, or Pingora's validation refused it: a malformed request
    /// line or header, ambiguous framing (the fork's check), several `Host` headers, userinfo,
    /// or a target authority that differs from `Host`.
    InvalidHead,
    /// The head passed Pingora's head cap (64 KiB in the fork) before it was complete.
    HeadTooLarge,
    /// `CONNECT`.
    Connect,
}

/// The head of a request Pingora refused, when Pingora parsed it before refusing.
#[derive(Clone, Copy)]
pub struct EarlyHead<'a> {
    /// The HTTP version.
    pub version: Version,
    /// The request target, byte for byte.
    pub target: &'a [u8],
    /// The client's headers.
    pub headers: &'a HeaderMap,
}

impl fmt::Debug for EarlyHead<'_> {
    /// Never the header values or the query.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EarlyHead")
            .field("version", &self.version)
            .field("path", &audit::loggable_path(self.target))
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// A transport failure while forwarding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The upstream refused the connection: `502`.
    ConnectRefused,
    /// The upstream reset or closed before a response: `502`.
    Reset,
    /// Connect timed out: `504`.
    ConnectTimeout,
    /// No response bytes within the read timeout: `504`.
    ReadTimeout,
    /// The request could not be written within the write timeout: `504`.
    WriteTimeout,
    /// A chunked body passed the limit: `413`, then both connections close.
    BodyTooLarge,
}

/// The listener-level settings, read for each accepted connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenerSettings {
    /// `KN_EDGE_PROXY_PROTOCOL`.
    pub proxy_protocol: ProxyProtocol,
    /// `edge.proxy-protocol.trusted-senders`.
    pub proxy_senders: Vec<Cidr>,
    /// `edge.proxy-protocol.header-timeout-ms`.
    pub proxy_header_timeout: Duration,
    /// `edge.downstream.max-connections`.
    pub max_connections: u64,
    /// `edge.downstream.keepalive-timeout-ms`.
    pub keepalive: Duration,
    /// `edge.downstream.header-read-timeout-ms`.
    pub header_read: Duration,
    /// `edge.downstream.body-read-idle-timeout-ms`.
    pub body_read_idle: Duration,
    /// `edge.downstream.write-idle-timeout-ms`.
    pub write_idle: Duration,
    /// `edge.downstream.linger-ms`.
    pub linger: Duration,
    /// `edge.upstream.idle-timeout-ms` (pooled upstream connections).
    pub upstream_idle: Duration,
    /// `edge.request.max-header-bytes`.
    pub max_header_bytes: u64,
}

/// What [`Edge::new`] is built from.
pub struct EdgeOptions {
    /// `KELTA_AUTH_ISSUER_URI`.
    pub issuer: IssuerBase,
    /// `KN_EDGE_PUBLIC_SCHEME`.
    pub public_scheme: PublicScheme,
    /// `KN_EDGE_PROXY_PROTOCOL`.
    pub proxy_protocol: ProxyProtocol,
    /// The upstream addresses.
    pub upstreams: Upstreams,
    /// The assertion signing key (PEM PKCS#8 P-256).
    pub signing_key: Secret<String>,
    /// The settings over core's layers (or a test source).
    pub settings: Settings,
    /// Core's internal API.
    pub core: Arc<dyn CoreApi>,
    /// kn-identity's key set.
    pub keys: Arc<dyn KeySource>,
    /// The guest budgets' ledger: `None` debits through [`Edge::admission`], and a test passes a
    /// fake.
    pub guest_ledger: Option<Arc<dyn GuestLedger>>,
    /// `KN_EDGE_TLS_PORT` is set (kn-dev spec p9/10 R22): the TLS listener serves the custom
    /// hosts, and the public listener answers them `421`.
    pub tls_listener: bool,
}

struct Inner {
    issuer: IssuerBase,
    public_scheme: PublicScheme,
    proxy_protocol: ProxyProtocol,
    upstreams: Upstreams,
    signer: Signer,
    settings: EdgeSettings,
    tenants: Tenants,
    routes: RouteRegistry,
    policies: Policies,
    tenant_policies: Arc<crate::tenant_policies::TenantPolicies>,
    jwks: Jwks,
    principals: Principals,
    pats: Pats,
    api_calls: ApiCalls,
    reporter: Reporter,
    revocations: Revocations,
    guest_ledger: Arc<dyn GuestLedger>,
    guest_slots: GuestSlots,
    /// Tenants whose settings view an anonymous guest request is loading in the background.
    cold_loads: Arc<Mutex<HashSet<Uuid>>>,
    admission: Arc<RateAdmission>,
    hosts: HostRegistry,
    certificates: Certificates,
    tls_listener: bool,
}

/// Whether `client` is in `edge.rate-limit.exempt-cidrs`. A value that cannot be read answers `503`,
/// as every unknown budget does: it never reads as exempt or as not.
fn is_exempt(platform: &Values, client: IpAddr) -> Result<bool, EdgeError> {
    let view = platform.view();
    let written = view
        .effective(kn_rate::policy::EXEMPT_CIDRS)
        .map_err(|_| EdgeError::RateLimitUnavailable)?;
    let cidrs: Vec<String> =
        serde_json::from_value(written.value.clone()).map_err(|_| EdgeError::RateLimitUnavailable)?;
    let mut exempt = false;
    for text in &cidrs {
        let cidr = kn_rate::keys::Cidr::parse(text).ok_or(EdgeError::RateLimitUnavailable)?;
        exempt |= cidr.contains(client);
    }
    Ok(exempt)
}

/// Ends a background view load's claim, however the load ended.
struct ColdLoad {
    loads: Arc<Mutex<HashSet<Uuid>>>,
    tenant: Uuid,
}

impl Drop for ColdLoad {
    fn drop(&mut self) {
        self.loads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.tenant);
    }
}

/// A path relative to its surface, as the rate policies match it.
fn relative_path(rest: &[&str]) -> String {
    format!("/{}", rest.join("/"))
}

/// What a denial records of the request, beyond the route check's answer, and what the org-tree
/// guard reads of it (kn-dev spec p9/02 R28).
struct Caller<'a> {
    method: &'a str,
    /// The parsed method.
    verb: Method,
    /// The segments after the base and the slug.
    rest: &'a [&'a str],
    client: IpAddr,
    user_agent: Option<&'a [u8]>,
    request_id: &'a str,
}

/// The edge: its registries and the pipeline. Cheap to clone.
#[derive(Clone)]
pub struct Edge {
    inner: Arc<Inner>,
}

impl fmt::Debug for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Edge")
            .field("issuer", &self.inner.issuer.as_str())
            .field("routes", &self.inner.routes)
            .field("tenants", &self.inner.tenants)
            .finish_non_exhaustive()
    }
}

/// The answer context of one request (step 14).
struct Answer {
    request_id: String,
    meta_path: String,
    json_api: bool,
    profile: String,
    route_id: String,
    cors: Option<(HeaderMap, HeaderMap)>,
    draining: bool,
    stamp: Stamp,
    /// The metadata URL of the resource route the request's path and method match (kn-dev spec
    /// p8/07 C4): every `401` names it.
    challenge: Option<String>,
}

fn header(value: &str) -> HeaderValue {
    HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// A verified credential: its user, how it was verified, the acting principal of a delegated
/// token, and what the assertion may name of it (`cexp` with `cjti` or `cpid`).
struct Verified {
    user: Uuid,
    /// The assignment the credential is bound to (kn-dev spec p9/02 R25): the assertion's `nid`
    /// and `aid`.
    binding: Binding,
    /// `oidc` (a sign-in's access token), `service` (a service principal's), `delegated` (a
    /// module's install acting for `user`, kn-dev spec p5/01) or `pat`.
    amr: &'static str,
    /// `act.sub` of a delegated token (kn-dev spec p5/01 C14), or of an impersonation token
    /// (spec p10/14 R45).
    actor: Option<Uuid>,
    /// A read-only impersonation (kn-dev spec p10/14 R46): the assertion's `ro`.
    read_only: bool,
    held: Held,
    /// The resource URI a resource token was admitted for on this route (kn-dev spec p8/07 C5):
    /// the assertion's `rsrc`.
    resource: Option<String>,
    /// An `app` token's `client_id`, the connected app it was issued to: the assertion's `capp`
    /// on a `credential-source` route (kn-dev spec p6/09 C2).
    app: Option<String>,
}

/// The route tag that names the creating credential (kn-dev spec p6/09 C2): a PAT's `cpid`, an
/// app token's `capp`, so the service can record what created a long-running job and stop it
/// when that credential is revoked.
const CREDENTIAL_SOURCE: &str = "credential-source";

/// Whether `route` names the creating credential.
fn names_credential(route: &Route) -> bool {
    route.tags.iter().any(|tag| tag == CREDENTIAL_SOURCE)
}

/// The credential a request carried, as the assertion names it.
enum Held {
    /// An access token: `exp` and `jti`.
    AccessToken { expires_at: i64, jti: String },
    /// Ordinary app access credential, never included in the native assertion. Only the exact
    /// browser enrollment proof may name it.
    AppAccessToken { expires_at: i64, jti: String },
    /// A PAT: `expiresAt` and its id (`pat-lookup.v1`).
    Pat { expires_at: i64, id: Uuid },
    /// A delegated token: the assertion names no credential of it (kn-service step 14 pairs
    /// `cjti` with `oidc` and `cpid` with `pat` only).
    Delegated,
}

impl Verified {
    /// The credential the assertion signs on `route` (kn-dev spec p2/02 E10, p4/06 C10, p5/01
    /// C13): on an acting module route the source credential, `cjti` for an access token and
    /// `cpid` for a PAT; on any other `ws` or `sse` route, and on a `credential-issuance` route
    /// (kn-dev spec p5/05 C11: the service reads the token's grant, its `auth_time`, server side),
    /// an access token's `cjti`; on a `credential-source` route a PAT's `cpid` (kn-dev spec p6/09
    /// C2). No other route carries `cpid`, and a delegated token never carries either.
    fn credential(&self, route: &Route) -> Option<Credential<'_>> {
        let acting = route.acts_for.is_some();
        let source = names_credential(route);
        let stream = matches!(route.kind, Kind::Ws | Kind::Sse);
        let issuance = route.tags.iter().any(|tag| tag == "credential-issuance");
        match &self.held {
            Held::AccessToken { expires_at, jti } if acting || stream || issuance => Some(Credential::AccessToken {
                expires_at: *expires_at,
                jti,
            }),
            Held::Pat { expires_at, id } if acting || source => Some(Credential::Pat {
                expires_at: *expires_at,
                id: *id,
            }),
            _ => None,
        }
    }

    /// The `capp` an `app` caller's assertion signs: its client id, on every route (kn-dev spec
    /// p10/15 R15; before it, on a `credential-source` route only, p6/09 C2).
    fn app(&self, _route: &Route) -> Option<&str> {
        if self.amr == AMR_APP { self.app.as_deref() } else { None }
    }
}

/// The token of `Authorization: Bearer <token>` (scheme case-insensitive, RFC 9110 §11.1).
fn bearer(value: &HeaderValue) -> Option<&str> {
    let text = value.to_str().ok()?;
    let (scheme, rest) = text.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = rest.trim_matches(' ');
    if token.is_empty() || token.contains(' ') {
        return None;
    }
    Some(token)
}

impl Edge {
    /// An edge over `options`, before any startup task ran.
    pub fn new(options: EdgeOptions) -> Result<Self, String> {
        // The tree table is embedded: an edge that cannot read it never starts (kn-dev spec p9/04 R9).
        crate::tree_guard::table()?;
        let signer = Signer::from_pem(&options.signing_key)?;
        let settings = EdgeSettings::new(options.settings, &options.issuer);
        let admission = RateAdmission::new(options.core.clone(), settings.clone());
        let guest_ledger = options
            .guest_ledger
            .unwrap_or_else(|| Arc::new(admission::LedgerGuests(admission.clone())));
        let read_timeout = settings
            .live_platform()
            .map(|values| values.millis(settings::CUSTOM_HOSTS_READ_TIMEOUT));
        let hosts = HostRegistry::new(options.core.clone(), read_timeout.clone());
        let certificates = Certificates::new(
            options.core.clone(),
            hosts.clone(),
            signer.clone(),
            TlsSettings {
                cache_entries: settings.live_platform().map(|values| {
                    usize::try_from(values.u64(settings::TLS_CERTIFICATE_CACHE_ENTRIES)).unwrap_or(usize::MAX)
                }),
                key_read_interval: settings
                    .live_platform()
                    .map(|values| values.seconds(settings::TLS_KEY_READ_INTERVAL)),
                read_timeout,
            },
        );
        Ok(Self {
            inner: Arc::new(Inner {
                tenants: Tenants::new(options.core.clone()),
                routes: RouteRegistry::new(options.core.clone(), options.upstreams.clone()),
                policies: Policies::new(options.core.clone()),
                tenant_policies: Arc::new(crate::tenant_policies::TenantPolicies::new(options.core.clone())),
                pats: Pats::new(options.core.clone()),
                api_calls: ApiCalls::new(options.core.clone()),
                reporter: Reporter::new(options.core.clone(), ReportLimits::live(&settings)),
                principals: Principals::new(options.core),
                jwks: Jwks::new(options.keys),
                revocations: Revocations::new(),
                guest_ledger,
                guest_slots: GuestSlots::default(),
                cold_loads: Arc::default(),
                admission,
                issuer: options.issuer,
                public_scheme: options.public_scheme,
                proxy_protocol: options.proxy_protocol,
                upstreams: options.upstreams,
                signer,
                settings,
                hosts,
                certificates,
                tls_listener: options.tls_listener,
            }),
        })
    }

    /// The edge of the bootstrap config: settings from core's layers endpoint, core's and
    /// kn-identity's internal clients, each call bounded by `edge.internal-call.timeout-ms`.
    pub fn from_config(config: &EdgeConfig) -> Result<Self, String> {
        let core_url = config
            .upstreams
            .core
            .as_ref()
            .ok_or_else(|| "the core address is not set".to_owned())?;
        let identity_internal = config
            .upstreams
            .identity_internal
            .as_ref()
            .ok_or_else(|| "kn-identity's internal address is not set".to_owned())?;
        let layers = Arc::new(
            HttpLayers::new(
                core_url.url(),
                config.internal_token.clone(),
                settings::PREFIXES.iter().map(|p| (*p).to_owned()).collect(),
                Duration::from_millis(
                    settings::fallback_registry()
                        .definition(INTERNAL_CALL_TIMEOUT)
                        .and_then(|d| d.default.as_u64())
                        .unwrap_or_default(),
                ),
            )
            .map_err(|e| e.to_string())?,
        );
        let settings = Settings::new(layers.clone(), settings::fallback_registry());
        let reader = EdgeSettings::new(settings.clone(), &config.issuer);
        let timeout = reader
            .live_platform()
            .map(|values| values.millis(INTERNAL_CALL_TIMEOUT));
        layers.set_timeout(timeout.clone());
        Self::new(EdgeOptions {
            issuer: config.issuer.clone(),
            public_scheme: config.public_scheme,
            proxy_protocol: config.proxy_protocol,
            upstreams: config.upstreams.clone(),
            signing_key: config.assertion_signing_key.clone(),
            settings,
            core: Arc::new(CoreClient::new(
                core_url,
                config.internal_token.clone(),
                timeout.clone(),
                reader
                    .live_platform()
                    .map(|values| values.millis(settings::TENANT_POLICY_RETRY_DELAY)),
            )),
            keys: Arc::new(IdentityClient::new(
                identity_internal,
                config.internal_token.clone(),
                timeout,
            )),
            guest_ledger: None,
            tls_listener: config.tls_port.is_some(),
        })
    }

    /// The custom-host registry (kn-dev spec p9/10 R19).
    pub fn hosts(&self) -> &HostRegistry {
        &self.inner.hosts
    }

    /// The TLS listener's certificates and handshake (kn-dev spec p9/10 R22).
    pub fn certificates(&self) -> &Certificates {
        &self.inner.certificates
    }

    /// Whether `KN_EDGE_TLS_PORT` is set.
    pub fn has_tls_listener(&self) -> bool {
        self.inner.tls_listener
    }

    /// The issuer base.
    pub fn issuer(&self) -> &IssuerBase {
        &self.inner.issuer
    }

    /// The upstream addresses.
    pub fn upstreams(&self) -> &Upstreams {
        &self.inner.upstreams
    }

    /// `KN_EDGE_PROXY_PROTOCOL`.
    pub fn proxy_protocol(&self) -> ProxyProtocol {
        self.inner.proxy_protocol
    }

    /// The assertion signer (its public key for `kn serve`'s verifiers).
    pub fn signer(&self) -> &Signer {
        &self.inner.signer
    }

    /// The settings.
    pub fn settings(&self) -> &EdgeSettings {
        &self.inner.settings
    }

    /// The tenant registry.
    pub fn tenants(&self) -> &Tenants {
        &self.inner.tenants
    }

    /// The route registry.
    pub fn routes(&self) -> &RouteRegistry {
        &self.inner.routes
    }

    /// The route policies.
    pub fn policies(&self) -> &Policies {
        &self.inner.policies
    }

    /// The JWKS cache.
    pub fn jwks(&self) -> &Jwks {
        &self.inner.jwks
    }

    /// Current immutable tenant policy snapshots, loaded only through lifecycle handlers.
    pub fn tenant_policies(&self) -> &Arc<crate::tenant_policies::TenantPolicies> {
        &self.inner.tenant_policies
    }

    /// Direct observed loss transition for all authorization state. Cache epochs reject any
    /// principal RPC that started before this transition, including profile/admin facts.
    pub fn invalidate_authorization(&self) {
        self.inner.tenant_policies.follower_lost();
        self.inner.policies.invalidate();
        self.inner.principals.drop_all();
        self.inner.pats.drop_all();
    }

    /// The principal cache.
    pub fn principals(&self) -> &Principals {
        &self.inner.principals
    }

    /// The PAT cache and the last-used window (kn-dev spec p2/01).
    pub fn pats(&self) -> &Pats {
        &self.inner.pats
    }

    /// The rate admission client (kn-dev spec p2/18).
    pub fn admission(&self) -> &Arc<RateAdmission> {
        &self.inner.admission
    }

    /// The in-flight guest requests (kn-dev spec p2/25).
    pub fn guest_slots(&self) -> &GuestSlots {
        &self.inner.guest_slots
    }

    /// The API calls forwarded since the last usage report (kn-dev spec p2/06).
    pub fn api_calls(&self) -> &ApiCalls {
        &self.inner.api_calls
    }

    /// The `access.denied` reporter (kn-dev spec p2/11).
    pub fn reporter(&self) -> &Reporter {
        &self.inner.reporter
    }

    /// The revocation view.
    pub fn revocations(&self) -> &Revocations {
        &self.inner.revocations
    }

    /// The config handlers (rule 3): the only places the registries change after their load.
    /// A handler whose fetch fails returns the error; the dispatcher then redelivers `reloaded`.
    pub fn dispatcher(&self) -> ConfigDispatcher {
        let edge = self.clone();
        let mut dispatcher = ConfigDispatcher::new();
        for name in crate::tenant_policies::INPUT_NAMES {
            let edge = edge.clone();
            dispatcher = dispatcher.on(name, move |delivery| {
                let observed = if !delivery.is_reloaded() {
                    edge.inner.tenant_policies.observe(&delivery)
                } else if name == crate::tenant_policies::AUTHZ_GENERATIONS {
                    edge.invalidate_authorization();
                    Ok(())
                } else {
                    Ok(())
                };
                async move { observed.map_err(Into::into) }
            });
        }
        dispatcher = dispatcher.on(EDGE_ROUTE_POLICIES, {
            let edge = edge.clone();
            move |delivery| {
                // Spec p2/14 → Platform route-policy change: the event closes the platform set
                // alone, marked pending first so no request reads the gap as a deny. `reloaded`
                // may follow lost state and closes everything.
                if delivery.is_reloaded() {
                    edge.invalidate_authorization();
                } else {
                    edge.inner.tenant_policies.platform_reloading(true);
                    edge.inner.policies.invalidate();
                }
                async { Ok(()) }
            }
        });
        // Kn-dev spec p9/10 R19, R22: the registry changes here only, and every host a delivery
        // touched loses its cached certificate.
        dispatcher = dispatcher.on(CUSTOM_HOSTS, {
            let edge = edge.clone();
            move |delivery| {
                let edge = edge.clone();
                async move {
                    let touched = edge.inner.hosts.apply(&delivery).await?;
                    edge.inner.certificates.drop_touched(&touched);
                    Ok(())
                }
            }
        });
        dispatcher = dispatcher
            .on(TENANTS, {
                let edge = edge.clone();
                move |delivery| {
                    let edge = edge.clone();
                    async move { edge.inner.tenants.apply(&delivery).await.map_err(Into::into) }
                }
            })
            .on(EDGE_ROUTES, {
                let edge = edge.clone();
                move |delivery| {
                    let edge = edge.clone();
                    async move { edge.inner.routes.apply(&delivery).await.map_err(Into::into) }
                }
            })
            .on(EDGE_ROUTE_POLICIES, {
                let edge = edge.clone();
                move |delivery| {
                    let edge = edge.clone();
                    async move {
                        if delivery.is_reloaded() {
                            // A route-policy event supersedes a fetch in flight and succeeds on
                            // its own, so it brings no `reloaded`; a backstop that stopped here
                            // would leave admission closed until its next tick.
                            match edge.inner.policies.apply(&delivery).await {
                                Err(PolicyError::Obsolete) => edge.inner.policies.apply(&delivery).await?,
                                other => other?,
                            }
                            edge.inner.tenant_policies.load_all().await?;
                            return Ok(());
                        }
                        let applied = edge.inner.policies.apply(&delivery).await;
                        // Before the mark clears: a request never meets no platform set and an
                        // open follower. The failed delivery then brings `reloaded`.
                        if applied.is_err() {
                            edge.inner.tenant_policies.follower_lost();
                        }
                        edge.inner.tenant_policies.platform_reloading(false);
                        Ok(applied?)
                    }
                }
            });
        for name in [PROFILE_SYSTEM_PERMISSIONS, PLATFORM_ADMINS] {
            let edge = edge.clone();
            dispatcher = dispatcher.on(name, move |delivery| {
                edge.inner.principals.on_config(&delivery);
                // `reloaded` (every NATS reconnect) drops the PAT cache too (kn-dev spec p2/01).
                edge.inner.pats.on_config(&delivery);
                edge.inner.admission.clear_memo();
                async { Ok(()) }
            });
        }
        for (index, name) in CONFIG_NAMES.into_iter().enumerate() {
            let edge = edge.clone();
            dispatcher = dispatcher.on(name, move |delivery| {
                let edge = edge.clone();
                async move {
                    if skips_settings_reload(&delivery, index) {
                        return Ok(());
                    }
                    edge.inner.settings.apply(&delivery).await.map_err(Into::into)
                }
            });
        }
        for name in crate::tenant_policies::INPUT_NAMES {
            let edge = edge.clone();
            dispatcher = dispatcher.on(name, move |delivery| {
                let edge = edge.clone();
                async move {
                    // Platform policy handler owns the one full reload after every pre-close.
                    if !delivery.is_reloaded() {
                        edge.inner.tenant_policies.apply_isolated(&delivery).await?;
                    }
                    Ok(())
                }
            });
        }
        dispatcher
    }

    /// The listener-level settings, read for each accepted connection.
    pub fn listener_settings(&self) -> ListenerSettings {
        let platform = self.inner.settings.platform();
        ListenerSettings {
            proxy_protocol: self.inner.proxy_protocol,
            proxy_senders: self.inner.settings.parsed().proxy_senders.clone(),
            proxy_header_timeout: platform.millis(PROXY_HEADER_TIMEOUT),
            max_connections: platform.u64(MAX_CONNECTIONS),
            keepalive: platform.millis(KEEPALIVE_TIMEOUT),
            header_read: platform.millis(HEADER_READ_TIMEOUT),
            body_read_idle: platform.millis(BODY_READ_IDLE_TIMEOUT),
            write_idle: platform.millis(WRITE_IDLE_TIMEOUT),
            linger: platform.millis(settings::LINGER),
            upstream_idle: platform.millis(UPSTREAM_IDLE_TIMEOUT),
            max_header_bytes: platform.u64(MAX_HEADER_BYTES),
        }
    }

    /// Counts a forwarded request's answer (`kn_edge_requests_total`); the edge's own replies
    /// are counted in [`Edge::decide`].
    pub fn record_response(&self, plan: &ForwardPlan, status: StatusCode) {
        metrics().request(&plan.route_id, status.as_u16());
    }

    /// After every answer, the edge's own or an upstream's: the request's duration, from its head
    /// to the answer's last byte (`kn_edge_request_duration_seconds`, kn-dev spec p5/17 C8).
    /// `label` is the answer's [`Stamp::label`].
    pub fn record_duration(&self, label: &str, method: &str, status: StatusCode, elapsed: std::time::Duration) {
        metrics().request_duration(label, method, status.as_u16(), elapsed.as_secs_f64());
    }

    /// Step 14 on an edge reply.
    fn finish(&self, answer: &Answer, reply: Reply) -> Decision {
        Decision::Reply(self.finish_reply(answer, reply))
    }

    /// Step 14 on an edge reply, as a [`Reply`].
    fn finish_reply(&self, answer: &Answer, mut reply: Reply) -> Reply {
        self.inner
            .settings
            .parsed()
            .profiles
            .apply(&answer.profile, &mut reply.headers);
        if let Some((set, append)) = &answer.cors {
            let mut edits = ResponseEdits::default();
            edits.extend(set.clone(), append.clone());
            edits.apply(&mut reply.headers);
        }
        reply.headers.insert(REQUEST_ID_HEADER, header(&answer.request_id));
        if answer.draining {
            reply.close = true;
        }
        if reply.close {
            reply.headers.insert(CONNECTION, HeaderValue::from_static("close"));
        }
        metrics().request(&answer.route_id, reply.status.as_u16());
        reply.stamp = Box::new(Stamp {
            request_id: answer.request_id.clone(),
            label: answer.route_id.clone(),
            ..answer.stamp.clone()
        });
        reply
    }

    fn refuse(&self, answer: &Answer, error: &EdgeError) -> Decision {
        let mut reply = render(error, &answer.request_id, &answer.meta_path, answer.json_api);
        if let Some(url) = &answer.challenge {
            errors::name_resource_metadata(&mut reply, error, url);
        }
        self.finish(answer, reply)
    }

    /// The answer to a request Pingora refused before any filter ran: the envelope with the
    /// `api` profile and `X-Request-Id`, and `Connection: close` (the connection always closes).
    /// `head` is the head Pingora parsed before refusing it, when it parsed one; `client` is the
    /// connection's client address, for the security event.
    ///
    /// - [`EarlyRefusal::Connect`]: `405 METHOD_NOT_ALLOWED`, no `Allow` (like a method outside
    ///   the route grammar).
    /// - [`EarlyRefusal::HeadTooLarge`]: `431 REQUEST_HEADERS_TOO_LARGE` with the
    ///   `edge.request.max-header-bytes` limit: a head over the fork's cap is over any value of
    ///   the setting.
    /// - [`EarlyRefusal::InvalidHead`], in the pipeline's order: a parsed head that fails a
    ///   framing rule is `400 BAD_REQUEST`; else a target that is not origin-form (an absolute-form
    ///   authority that differs from `Host`, say) is `400 INVALID_PATH`; anything else is
    ///   `400 BAD_REQUEST`.
    pub fn early_reply(&self, refusal: EarlyRefusal, head: Option<EarlyHead<'_>>, client: Option<IpAddr>) -> Reply {
        let refused = |reason: &str| {
            if let Some(client) = client {
                audit::request_refused(client, reason);
            }
        };
        let error = match refusal {
            EarlyRefusal::Connect => EdgeError::MethodNotAllowed {
                method: "CONNECT".to_owned(),
                allow: Vec::new(),
            },
            EarlyRefusal::HeadTooLarge => {
                refused("head-too-large");
                EdgeError::HeadersTooLarge(self.inner.settings.platform().u64(MAX_HEADER_BYTES))
            }
            EarlyRefusal::InvalidHead => match head {
                Some(head) => match framing::check(head.version, head.headers) {
                    Err(framing) => {
                        refused(framing.as_str());
                        EdgeError::BadRequest
                    }
                    Ok(_) if head.target.first() != Some(&b'/') => {
                        tracing::debug!(reason = "not-origin-form", "request path refused");
                        EdgeError::InvalidPath
                    }
                    Ok(_) => {
                        refused("malformed-head");
                        EdgeError::BadRequest
                    }
                },
                None => {
                    refused("malformed-head");
                    EdgeError::BadRequest
                }
            },
        };
        let answer = Answer {
            request_id: RequestId::generate().as_str().to_owned(),
            meta_path: head.map(|head| audit::loggable_path(head.target)).unwrap_or_default(),
            json_api: answers_json_api(head.map(|head| head.target), head.map(|head| head.headers)),
            profile: DEFAULT_PROFILE.to_owned(),
            route_id: "-".to_owned(),
            cors: None,
            draining: false,
            stamp: Stamp::default(),
            challenge: None,
        };
        let mut reply = render(&error, &answer.request_id, &answer.meta_path, answer.json_api);
        reply.close = true;
        self.finish_reply(&answer, reply)
    }

    /// How the adapter's entry span relates to the client's trace context (step 4's decision,
    /// the same one [`ForwardPlan::trace`] carries), known before [`Edge::decide`] so the entry
    /// span covers the decision and its steps' child spans. `None` for a health or info request,
    /// which is not traced.
    pub fn client_trace(&self, head: &RequestHead) -> Option<ClientTrace> {
        if health::is_health_request(&head.method, &head.target) {
            return None;
        }
        let connection = client_ip::connection_address(head.peer, head.proxy_source);
        let parsed = self.inner.settings.parsed();
        Some(trace::client_trace(
            &head.headers,
            client_ip::is_trusted(&parsed.trusted_proxies, connection),
        ))
    }

    /// The custom host this request names (kn-dev spec p9/10 R20, R22), or `None` for any other
    /// host. On the TLS listener the `Host` must be the connection's SNI and still a host of the
    /// registry; on the public listener a custom host is misdirected while the TLS listener
    /// serves custom hosts. Both are `421`.
    fn custom_host(&self, head: &RequestHead, raw_host: Option<&str>) -> Result<Option<CustomHost>, EdgeError> {
        let name = raw_host
            .and_then(|value| routing::normalize_host(value, PublicScheme::Https))
            .map(|host| host_name(&host).to_owned());
        if let Some(sni) = &head.tls_sni {
            if name.as_deref() != Some(sni.as_str()) {
                return Err(EdgeError::MisdirectedRequest);
            }
            return self.inner.hosts.get(sni).map(Some).ok_or(EdgeError::MisdirectedRequest);
        }
        let Some(found) = name.and_then(|name| self.inner.hosts.get(&name)) else {
            return Ok(None);
        };
        if self.inner.tls_listener {
            return Err(EdgeError::MisdirectedRequest);
        }
        Ok(Some(found))
    }

    /// Steps 1–14 for one request head.
    ///
    /// Each step that can wait is a child span of the current span (`edge.rate.preauth`,
    /// `edge.tenant.learn`, `edge.module-route`, `edge.tenant.settings`, `edge.authenticate`,
    /// `edge.rate.postauth`, `edge.guest`), so a request's time before the forward shows in its
    /// trace; the adapter runs `decide` inside `edge.decide`, a child of the entry span.
    pub async fn decide(&self, head: &RequestHead, phase: Phase) -> Decision {
        let mut answer = Answer {
            request_id: RequestId::generate().as_str().to_owned(),
            meta_path: audit::loggable_path(&head.target),
            json_api: answers_json_api(Some(&head.target), Some(&head.headers)),
            profile: DEFAULT_PROFILE.to_owned(),
            route_id: "-".to_owned(),
            cors: None,
            draining: phase == Phase::Draining,
            stamp: Stamp::default(),
            challenge: None,
        };
        let connection = client_ip::connection_address(head.peer, head.proxy_source);

        // 1. Framing (the rules the edge's code checks; the fork checks the rest).
        let length = match framing::check(head.version, &head.headers) {
            Ok(length) => length.or(head.content_length),
            Err(refusal) => {
                audit::request_refused(connection, refusal.as_str());
                return self.refuse(&answer, &EdgeError::BadRequest);
            }
        };
        // Health and info are built in, ahead of the route table and of readiness.
        if health::is_health_request(&head.method, &head.target) {
            return Decision::Health;
        }
        if phase == Phase::Starting || !self.inner.tenants.is_loaded() || !self.inner.hosts.is_loaded() {
            return self.refuse(&answer, &EdgeError::UNAVAILABLE);
        }
        let Some(table) = self.inner.routes.current() else {
            return self.refuse(&answer, &EdgeError::UNAVAILABLE);
        };

        // 2. The request id is `answer.request_id`. 3. Strip.
        let mut headers = head.headers.clone();
        let stripped = match strip::strip(&mut headers) {
            Ok(stripped) => stripped,
            Err(strip::NominatesEdgeHeader(_)) => {
                audit::request_refused(connection, "connection-nominates-an-edge-header");
                return self.refuse(&answer, &EdgeError::BadRequest);
            }
        };

        // 4. Client address and public scheme.
        let parsed = self.inner.settings.parsed();
        let platform = self.inner.settings.platform();
        let client = client_ip::resolve(connection, &stripped.forwarded_for, &parsed.trusted_proxies);
        let scheme = client_ip::public_scheme(
            self.inner.public_scheme,
            self.inner.proxy_protocol,
            head.peer,
            stripped.forwarded_proto.as_deref(),
            &parsed.trusted_proxies,
        );
        let client_trace = trace::client_trace(
            &head.headers,
            client_ip::is_trusted(&parsed.trusted_proxies, connection),
        );

        // 5. Method, path hygiene, header bytes.
        let Some(method) = Method::parse(&head.method) else {
            return self.refuse(
                &answer,
                &EdgeError::MethodNotAllowed {
                    method: head.method.clone(),
                    allow: Vec::new(),
                },
            );
        };
        let path = match routing::check_target(&head.target, platform.u64(MAX_TARGET_BYTES)) {
            Ok(path) => path,
            Err(routing::PathError::TooLong(limit)) => return self.refuse(&answer, &EdgeError::UriTooLong(limit)),
            Err(problem) => {
                tracing::debug!(reason = problem.reason(), "request path refused");
                return self.refuse(&answer, &EdgeError::InvalidPath);
            }
        };
        let max_header_bytes = platform.u64(MAX_HEADER_BYTES);
        if limits::header_bytes(&head.headers) > max_header_bytes {
            return self.refuse(&answer, &EdgeError::HeadersTooLarge(max_header_bytes));
        }

        // 6. Base and tenant. A custom host names its tenant (kn-dev spec p9/10 R20–R22): its
        // public scheme is `https`, and its `Host` must be the connection's SNI on the TLS
        // listener.
        let raw_host = headers.get(HOST).and_then(|v| v.to_str().ok());
        let custom = match self.custom_host(head, raw_host) {
            Ok(custom) => custom,
            Err(error) => return self.refuse(&answer, &error),
        };
        let scheme = if custom.is_some() || head.tls_sni.is_some() {
            PublicScheme::Https
        } else {
            scheme
        };
        let location = match &custom {
            Some(custom) => {
                let Some(holder) = self.inner.tenants.routable_by_id(custom.tenant_id) else {
                    return self.refuse(&answer, &EdgeError::TenantNotFound(custom.host.clone()));
                };
                routing::locate_custom(&table, &holder.slug, &path)
            }
            None => {
                let host = raw_host.and_then(|v| routing::normalize_host(v, scheme));
                routing::locate(&table, &self.inner.issuer, host.as_deref(), method, &path)
            }
        };
        answer.meta_path.clone_from(&location.meta_path);
        // The preauth bundle (spec p2/18, Admission item 1): after `locate` and an in-memory route
        // find, before `learn` and any tenant work. An unlimited policy makes no call.
        let pat_claim = match self
            .preauth(
                head,
                &headers,
                &table,
                &location,
                method,
                path.path(),
                client,
                &platform,
            )
            .instrument(tracing::info_span!("edge.rate.preauth"))
            .await
        {
            Ok(claim) => claim,
            Err(error) => return self.refuse(&answer, &error),
        };
        let not_found = EdgeError::NotFound {
            method: head.method.clone(),
            path: location.meta_path.clone(),
        };
        let (base, with_root, tenant) = match &location.scope {
            Scope::NotFound => return self.refuse(&answer, &not_found),
            Scope::Tenantless { base, with_root } => (*base, *with_root, None),
            Scope::Tenant { base, slug } => {
                let tenant = match self.inner.tenants.routable(slug) {
                    Some(tenant) => tenant,
                    // Spec p2/14: a tenant created through another replica is routable at once.
                    // Only core's confirmed answer is a `404`; no answer is a `503`.
                    None => match self
                        .inner
                        .tenants
                        .learn(slug)
                        .instrument(tracing::info_span!("edge.tenant.learn"))
                        .await
                    {
                        Learned::Found(tenant) => tenant,
                        Learned::NotFound => {
                            return self.refuse(&answer, &EdgeError::TenantNotFound(slug.clone()));
                        }
                        Learned::Unavailable => {
                            let unavailable = EdgeError::ServiceUnavailable { retry_after: Some(1) };
                            return self.refuse(&answer, &unavailable);
                        }
                    },
                };
                answer.stamp.tenant = Some(tenant.id);
                if routing::is_reserved_after_slug(&location.rest) {
                    return self.refuse(&answer, &not_found);
                }
                (*base, false, Some((slug.clone(), tenant)))
            }
        };

        // 7. Route.
        let rest: Vec<&str> = location.rest.iter().map(String::as_str).collect();
        let kind = location.custom;
        let compiled = match table.find_kind(base, tenant.is_some(), with_root, &rest, method, kind) {
            Found::Route(route) => route,
            Found::MethodNotAllowed(allow) => {
                match table.find_kind(base, tenant.is_some(), with_root, &rest, Method::Get, kind) {
                    // A preflight of a `cors: public` route, whose one method is `GET` (kn-dev spec
                    // p8/07 C3): step 8 answers it.
                    Found::Route(route)
                        if route.route.cors == Cors::Public && cors::is_preflight(&head.method, &headers) =>
                    {
                        route
                    }
                    _ => {
                        return self.refuse(
                            &answer,
                            &EdgeError::MethodNotAllowed {
                                method: head.method.clone(),
                                allow,
                            },
                        );
                    }
                }
            }
            Found::NotFound => return self.refuse(&answer, &not_found),
        };
        // 7 (module routes, kn-dev spec p4/06 C9): a request that matches the `module-routes`
        // handler is decided against the tenant document's `moduleRoutes`, and the matched derived
        // route is the route for every later step. A preflight keeps the platform route, whose
        // step 8 answers it before any match.
        let derived = if compiled.route.target == Target::Handler(Handler::ModuleRoutes) {
            answer.profile.clone_from(&compiled.route.response_headers);
            answer.route_id.clone_from(&compiled.route.id);
            let Some(tenant) = tenant.as_ref() else {
                // The route validator requires `tenant: true`.
                return self.refuse(&answer, &not_found);
            };
            // Kn-dev spec p8/07 C4: a `401` on a resource route names its metadata, the anonymous
            // `401` of the match included.
            answer.challenge = self.module_challenge(tenant, &rest, method, &platform);
            let caller = Caller {
                method: &head.method,
                verb: method,
                rest: &rest,
                client,
                user_agent: headers.get(USER_AGENT).map(HeaderValue::as_bytes),
                request_id: &answer.request_id,
            };
            match self
                .module_route(
                    &compiled.route,
                    tenant,
                    head,
                    &headers,
                    &rest,
                    method,
                    &platform,
                    &caller,
                )
                .instrument(tracing::info_span!("edge.module-route"))
                .await
            {
                Ok(derived) => derived,
                Err(ModuleMiss::NotFound) => return self.refuse(&answer, &not_found),
                Err(ModuleMiss::Refused(error)) => return self.refuse(&answer, &error),
            }
        } else {
            None
        };
        let module_route = derived.is_some();
        let route = derived.as_ref().unwrap_or(&compiled.route);
        if let (Some(derived), Some((slug, _))) = (&derived, &tenant) {
            let base = platform.get::<String>(settings::PUBLIC_BASE_URL);
            answer.challenge = resource::of_route(&base, slug, derived).and_then(|uri| resource::metadata_url(&uri));
        }
        answer.stamp.route = Some(route.id.clone());
        answer.profile.clone_from(&route.response_headers);
        if module_route {
            // One label for every derived route (spec p4/06 C21).
            MODULE_ROUTE_LABEL.clone_into(&mut answer.route_id);
        } else {
            answer.route_id.clone_from(&route.id);
        }
        // 7a. A `ws` route forwards only a WebSocket upgrade, checked before the credential
        // (kn-dev spec p2/02 E7).
        if route.kind == Kind::Ws
            && let Err(refusal) = upgrade::check(head.version, &head.headers)
        {
            tracing::debug!(route = %route.id, reason = refusal.as_str(), "not a WebSocket upgrade");
            let version = refusal == UpgradeRefusal::WebSocketVersion;
            return self.refuse(&answer, &EdgeError::UpgradeRequired { version });
        }
        // An anonymous request on a `guest` route never waits on a cold tenant view (kn-dev spec
        // p2/18 → Guest budget, step 2): a miss is unknown and loads in the background. A tenant
        // that would not admit a guest keeps the ordinary load, so its `401` stays a `401`.
        let guest_media = kn_routes::guest_media_operation(route);
        if route.guest_media && guest_media.is_none() {
            return self.refuse(&answer, &not_found);
        }
        if guest_media.is_some()
            && custom
                .as_ref()
                .is_some_and(|host| tenant.as_ref().is_none_or(|(_, doc)| host.org_node_id != doc.id))
        {
            return self.refuse(&answer, &not_found);
        }
        let anonymous_guest = (guest_media.is_some()
            || (route.auth == Auth::Guest && !headers.contains_key(AUTHORIZATION)))
            && !cors::is_preflight(&head.method, &headers);
        let values = match &tenant {
            None => platform.clone(),
            Some((_, doc)) => match self.cold_guest(route, doc.id, anonymous_guest) {
                Some(Ok(values)) => values,
                Some(Err(error)) => return self.refuse(&answer, &error),
                None => match self
                    .tenant_values(doc.id)
                    .instrument(tracing::info_span!("edge.tenant.settings"))
                    .await
                {
                    Some(values) => values,
                    None => return self.refuse(&answer, &EdgeError::UNAVAILABLE),
                },
            },
        };

        // 8. CORS.
        let mut upstream_preflight = false;
        match route.cors {
            Cors::Edge if guest_media == Some(kn_service::assertion::GuestMediaAdmission::Content) => {
                // Images can be embedded without a credentialed cross-origin fetch. This route
                // never emits CORS headers, including when the request sends Origin.
                if cors::is_preflight(&head.method, &headers) {
                    return self.refuse(&answer, &not_found);
                }
            }
            Cors::Edge => match cors::decide(&head.method, &headers, scheme, &values.cors_origins(), &parsed.cors) {
                CorsOutcome::NotCors => {}
                CorsOutcome::Allowed(origin) => answer.cors = Some(cors::response_headers(&origin, &parsed.cors)),
                CorsOutcome::Preflight(origin) => {
                    let reply = Reply {
                        status: StatusCode::NO_CONTENT,
                        headers: cors::preflight_headers(&origin, &parsed.cors),
                        body: Bytes::new(),
                        close: false,
                        stamp: Box::default(),
                    };
                    return self.finish(&answer, reply);
                }
                CorsOutcome::Refused => {
                    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok()).unwrap_or_default();
                    audit::cors_refused(&route.id, origin);
                    return self.refuse(&answer, &EdgeError::InvalidCors);
                }
            },
            Cors::Upstream => upstream_preflight = cors::is_preflight(&head.method, &headers),
            // Kn-dev spec p8/07 C3: public metadata, so no origin is refused.
            Cors::Public => {
                if cors::is_preflight(&head.method, &headers) {
                    let reply = Reply {
                        status: StatusCode::NO_CONTENT,
                        headers: cors::public_preflight_headers(&headers, &parsed.cors),
                        body: Bytes::new(),
                        close: false,
                        stamp: Box::default(),
                    };
                    return self.finish(&answer, reply);
                }
                answer.cors = Some(cors::public_response_headers());
            }
        }

        // 9. Body limit.
        let max_body_bytes = limits::max_body_bytes(route, &values);
        if length.is_some_and(|n| n > max_body_bytes) {
            return self.refuse(&answer, &EdgeError::PayloadTooLarge(max_body_bytes));
        }

        // 10. Credential. 11. Principal. 12. Route check. A public route reads none of them; a
        // preflight on an upstream-CORS route carries no credential and skips them.
        let verified = if route.auth == Auth::Public || upstream_preflight {
            None
        } else {
            let caller = Caller {
                method: &head.method,
                verb: method,
                rest: &rest,
                client,
                user_agent: headers.get(USER_AGENT).map(HeaderValue::as_bytes),
                request_id: &answer.request_id,
            };
            match self
                .authenticate(route, tenant.as_ref(), &headers, &platform, &caller)
                .instrument(tracing::info_span!("edge.authenticate"))
                .await
            {
                Ok(verified) => verified,
                Err(error) => return self.refuse(&answer, &error),
            }
        };
        // The user of a credential verified for this tenant (kn-dev spec p5/17 C2): `authenticate`
        // refuses a token of another tenant on a tenant route.
        if tenant.is_some() {
            answer.stamp.user = verified.as_ref().map(|v| v.user);
        }
        drop(pat_claim);
        // The postauth bundle (spec p2/18, Admission item 2): a verified member's tenant work.
        let mut allowance = None;
        if let (Some(verified), Some((_, doc))) = (&verified, &tenant)
            && is_api_target(&head.target)
        {
            match self
                .postauth(
                    doc.id,
                    verified.user,
                    verified.binding.node,
                    verified.app.as_deref().filter(|_| verified.amr == "app"),
                    &values,
                    &platform,
                    client,
                    &head.method,
                    &rest,
                )
                .instrument(tracing::info_span!("edge.rate.postauth"))
                .await
            {
                Ok(granted) => allowance = granted,
                Err(error) => return self.refuse(&answer, &error),
            }
        }
        // A `guest` route with no credential: guest admission, then the budgets (kn-dev spec
        // p2/25). A sent credential was checked above, as on a `required` route.
        let guest_slot =
            if (route.auth == Auth::Guest || guest_media.is_some()) && verified.is_none() && !upstream_preflight {
                match self
                    .admit_guest(route, tenant.as_ref(), &values, method, &rest)
                    .instrument(tracing::info_span!("edge.guest"))
                    .await
                {
                    Ok(slot) => Some(Arc::new(slot)),
                    Err(EdgeError::MissingAuthorization) if guest_media.is_some() => {
                        return self.refuse(&answer, &not_found);
                    }
                    Err(error) => return self.refuse(&answer, &error),
                }
            } else {
                None
            };

        // 13. The edge-local handler, or forward.
        let service = match route.target {
            Target::Handler(Handler::Robots) => {
                return self.finish(
                    &answer,
                    robots(method, self.settings().platform().get::<String>(settings::ROBOTS_TXT)),
                );
            }
            Target::Handler(Handler::CustomHost) => {
                // Kn-dev spec p9/10 C19: the shell asks which tenant a custom host holds.
                let Some(custom) = &custom else {
                    return self.refuse(&answer, &not_found);
                };
                let Some(holder) = self.inner.tenants.routable_by_id(custom.tenant_id) else {
                    return self.refuse(&answer, &EdgeError::TenantNotFound(custom.host.clone()));
                };
                let mut reply = self.finish_reply(&answer, custom_host_document(method, &holder.slug));
                reply
                    .headers
                    .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
                return Decision::Reply(reply);
            }
            Target::Handler(Handler::AppleAppSiteAssociation) => {
                let ids = self.settings().platform().get::<Vec<String>>(settings::APPLE_APP_IDS);
                return match apple_app_site_association(method, &ids) {
                    Some(reply) => self.finish(&answer, reply),
                    None => self.refuse(&answer, &not_found),
                };
            }
            Target::Handler(Handler::ProtectedResourceMetadata) => {
                return match self.protected_resource_metadata(path.path(), &platform) {
                    Some(reply) => {
                        metrics().protected_resource_metadata(PRM_OK);
                        let mut reply = self.finish_reply(&answer, reply);
                        // The document is public and changes only with an install: the module
                        // profile's other headers stay (kn-dev spec p8/07 C3).
                        reply
                            .headers
                            .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
                        reply.headers.remove(PRAGMA);
                        Decision::Reply(reply)
                    }
                    None => {
                        metrics().protected_resource_metadata(PRM_NOT_FOUND);
                        self.refuse(&answer, &not_found)
                    }
                };
            }
            // Only a preflight that step 8 did not answer gets here (no `Origin`-less request is a
            // preflight, so in practice nothing does): no derived route was matched.
            Target::Handler(Handler::NotFound | Handler::ModuleRoutes) => return self.refuse(&answer, &not_found),
            Target::Service(service) => service,
        };
        let Some(address) = registry::address(&self.inner.upstreams, service) else {
            return self.refuse(&answer, &EdgeError::UNAVAILABLE);
        };
        let target = location.forwarded_target;
        let mut set = HeaderMap::new();
        set.insert(REQUEST_ID_HEADER, header(&answer.request_id));
        set.insert(X_FORWARDED_FOR, header(&client.to_string()));
        set.insert(X_FORWARDED_PROTO, HeaderValue::from_static(scheme.as_str()));
        if let Some(host) = headers.get(HOST) {
            set.insert(X_FORWARDED_HOST, host.clone());
        }
        let mut web_enrollment = None;
        if let Some((_, doc)) = &tenant {
            let htu = String::from_utf8_lossy(&target);
            if !module_route
                && route.owner == web_enrollment::AUDIENCE
                && route.id == "notify.push-devices.register"
                && service == Service::Notify
                && route.auth == Auth::Required
                && route.kind == Kind::Http
                && route.path == "/api/notify/push-devices"
                && head.method == "POST"
                && web_enrollment::target_slug(&htu).is_some()
                && identity_json_api(head)
                && let Some(caller) = verified.as_ref()
                && caller.amr == AMR_APP
                && caller.actor.is_none()
                && caller.resource.is_none()
                && !caller.read_only
                && let Some(app) = caller.app.as_ref()
                && let Held::AppAccessToken { expires_at, jti } = &caller.held
            {
                // Known lengths fit exactly; a chunked/unframed size can only be pre-read if
                // the existing route limit fits the replay buffer. Otherwise no web proof.
                let read_limit = head.content_length.unwrap_or(max_body_bytes);
                if read_limit <= max_body_bytes && read_limit <= WEB_ENROLLMENT_REPLAY_BYTES {
                    web_enrollment = Some(PendingWebEnrollment {
                        tenant: doc.id,
                        user: caller.user,
                        binding: caller.binding,
                        client_id: app.clone(),
                        access_expiry_seconds: *expires_at,
                        jti: Secret::new(jti.clone()),
                        host_node: custom.as_ref().map(|c| c.org_node_id),
                        read_limit,
                    });
                }
            }
            let claims = Claims {
                audience: service.as_str(),
                tenant: doc.id,
                subject: verified.as_ref().map(|v| v.user),
                binding: verified.as_ref().map(|v| v.binding),
                amr: verified.as_ref().map_or(AMR_OIDC, |v| v.amr),
                actor: verified.as_ref().and_then(|v| v.actor),
                read_only: verified.as_ref().is_some_and(|v| v.read_only),
                method: &head.method,
                target: &htu,
                client,
                now: Timestamp::now().as_second(),
                // A stream ends with its credential: `ws` (kn-dev spec p2/02 E10) and `sse` routes
                // (spec p4/06 C10) carry `cexp` and `cjti`; an acting route carries the source
                // credential (spec p5/01 C13).
                credential: verified.as_ref().and_then(|v| v.credential(route)),
                // Kn-dev spec p10/15 R12: an `app` token's stream credential is admitted by the
                // service only on a `ws` route, so the assertion says it is one.
                ws_app: route.kind == Kind::Ws && verified.as_ref().is_some_and(|v| v.amr == AMR_APP),
                // Kn-dev spec p8/07 C5: the resource URI this route's 6a checked.
                resource: verified.as_ref().and_then(|v| v.resource.as_deref()),
                // Kn-dev spec p6/09 C2: an `app` caller's client id on a `credential-source` route.
                app: verified.as_ref().and_then(|v| v.app(route)),
                // Kn-dev spec p9/10 R23: the custom host's org node, on custom-host requests only.
                host_node: custom.as_ref().map(|c| c.org_node_id),
            };
            let signed = match guest_media {
                Some(operation) if guest_slot.is_some() => self.inner.signer.sign_guest_media(&claims, operation),
                Some(_) => None,
                None => self.inner.signer.sign(&claims),
            };
            let Some(assertion) = signed.and_then(|a| HeaderValue::from_str(&a).ok()) else {
                tracing::error!(route = %route.id, "the assertion could not be signed");
                return self.refuse(&answer, &EdgeError::UNAVAILABLE);
            };
            set.insert(KN_ASSERTION, assertion);
        }
        let mut remove = stripped.removed;
        remove.extend([TRACEPARENT, TRACESTATE]);
        if !route.forward_credentials {
            remove.extend([AUTHORIZATION, COOKIE]);
        }
        if route.kind == Kind::Ws {
            // Authenticate refused an unreadable header, so the default is never used.
            let offered = Offered::read(&headers).unwrap_or_default();
            forward::ws_request_edits(&offered, &mut remove, &mut set);
        }
        remove.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        remove.dedup();
        let mut response = ResponseEdits {
            profile: route.response_headers.clone(),
            upstream_templates: parsed.profiles.upstream_templates(&route.response_headers).to_vec(),
            script_hashes: parsed.profiles.has_script_hashes(&route.response_headers),
            upstream_allow_origin: route.cors == Cors::Upstream,
            ..ResponseEdits::default()
        };
        parsed.profiles.apply(&route.response_headers, &mut response.set);
        if let Some((cors_set, cors_append)) = answer.cors.take() {
            response.extend(cors_set, cors_append);
        }
        response.set.insert(REQUEST_ID_HEADER, header(&answer.request_id));
        if answer.draining {
            response.set.insert(CONNECTION, HeaderValue::from_static("close"));
        }
        if let Some(allowance) = &allowance {
            admission::allowance_headers(allowance, Timestamp::now().as_second(), &mut response.set);
        }
        // A guest request spends the guest budget, never the tenant's (kn-dev spec p2/25, C23).
        // An anonymous call of a `public` module route is not the tenant's use of the API (kn-dev
        // spec p4/06 C10): only `required` derived routes are counted.
        if let Some((_, doc)) = &tenant
            && is_api_target(&head.target)
            && guest_slot.is_none()
            && !(module_route && route.auth == Auth::Public)
        {
            // Kn-dev spec p9/11 R26: at the credential's node; a call with no binding at the root.
            let node = verified.as_ref().map_or(doc.id, |verified| verified.binding.node);
            self.inner.api_calls.record(doc.id, node, Timestamp::now());
        }
        Decision::Forward(Box::new(ForwardPlan {
            route_id: if module_route {
                MODULE_ROUTE_LABEL.to_owned()
            } else {
                route.id.clone()
            },
            service,
            upstream: address.authority(),
            method: head.method.clone(),
            target,
            remove,
            set,
            max_body_bytes,
            timeouts: limits::timeouts(route, &platform),
            deny_upgrades: route.kind != Kind::Ws,
            retry_idempotent: limits::is_idempotent(&head.method),
            response,
            request_id: answer.request_id.clone(),
            tenant: tenant.as_ref().map(|(_, doc)| doc.id),
            amr: verified.as_ref().map(|v| v.amr),
            actor: verified.as_ref().and_then(|v| v.actor),
            stamp: Stamp {
                request_id: answer.request_id.clone(),
                label: answer.route_id.clone(),
                ..answer.stamp
            },
            client,
            trace: client_trace,
            close: answer.draining,
            meta_path: answer.meta_path,
            json_api: answer.json_api,
            _guest_slot: guest_slot,
            web_enrollment,
        }))
    }

    /// Complete the one pending browser proof after the transport has read the entire unchanged
    /// identity-encoded body into its replay buffer. Native and malformed web input retain their
    /// ordinary assertions; the protected web authority refuses a missing proof.
    pub fn complete_web_enrollment(&self, plan: &mut ForwardPlan, body: &[u8]) {
        let Some(pending) = plan.web_enrollment.take() else {
            return;
        };
        if body.len() as u64 > pending.read_limit {
            return;
        }
        let Ok(target) = std::str::from_utf8(&plan.target) else {
            return;
        };
        let claims = Claims {
            audience: plan.service.as_str(),
            tenant: pending.tenant,
            subject: Some(pending.user),
            binding: Some(pending.binding),
            amr: AMR_APP,
            actor: None,
            read_only: false,
            method: &plan.method,
            target,
            client: plan.client,
            now: Timestamp::now().as_second(),
            credential: Some(Credential::AccessToken {
                expires_at: pending.access_expiry_seconds,
                jti: pending.jti.expose(),
            }),
            resource: None,
            app: Some(&pending.client_id),
            ws_app: false,
            host_node: pending.host_node,
        };
        if let Some(assertion) = self
            .inner
            .signer
            .sign_web_enrollment(&claims, body)
            .and_then(|value| HeaderValue::from_str(&value).ok())
        {
            plan.set.insert(KN_ASSERTION, assertion);
        }
    }

    /// Guest admission on a `guest` route with no credential (kn-dev spec p2/25 → Edge admission,
    /// Budget): the snapshot's gate, then the budgets, so a tenant with no guests pays no ledger
    /// call. The answer holds the request's in-flight slot.
    async fn admit_guest(
        &self,
        route: &Route,
        tenant: Option<&(String, TenantDoc)>,
        values: &Values,
        method: Method,
        rest: &[&str],
    ) -> Result<GuestSlot, EdgeError> {
        let id = tenant.map(|(_, doc)| doc.id);
        let no_credential = || {
            metrics().auth_refused("missing");
            audit::auth_refused("missing", &route.id, id);
            EdgeError::MissingAuthorization
        };
        // The route validator requires `tenant: true`.
        let Some(id) = id else {
            return Err(no_credential());
        };
        match self.inner.tenant_policies.guest_gate(&self.inner.policies, route, id) {
            GuestGate::Admit => {}
            GuestGate::Refuse => return Err(no_credential()),
            GuestGate::Closed => return Err(EdgeError::ServiceUnavailable { retry_after: Some(1) }),
        }
        let (calls_per_day, records_per_day) = match (
            guest::budget(values, guest::CALLS_PER_DAY),
            guest::budget(values, guest::RECORDS_PER_DAY),
        ) {
            (Budget::Off, _) | (_, Budget::Off) => return Err(no_credential()),
            (Budget::Limit(calls), Budget::Limit(records)) => (calls, records),
            _ => return Err(EdgeError::RateLimitUnavailable),
        };
        let view = values.view();
        let raw = |key: &str| view.effective(key).map(|effective| effective.value.clone());
        let (Ok(calls), Ok(records), Ok(burst)) = (
            raw(kn_rate::policy::GUEST_CALLS_PER_DAY),
            raw(kn_rate::policy::GUEST_RECORDS_PER_DAY),
            raw(kn_rate::policy::GUEST_BURST_SECONDS),
        ) else {
            return Err(EdgeError::RateLimitUnavailable);
        };
        let policy =
            kn_rate::GuestPolicy::read(id, &calls, &records, &burst).map_err(|_| EdgeError::RateLimitUnavailable)?;
        let Some(cap) = guest::max_concurrent(values) else {
            return Err(EdgeError::RateLimitUnavailable);
        };
        let Some(slot) = self.inner.guest_slots.acquire(id, cap) else {
            return Err(EdgeError::RateLimitExceeded);
        };
        let path = relative_path(rest);
        let debit = GuestDebit {
            tenant: id,
            calls_per_day,
            records_per_day,
            create: kn_rate::guest_create_attempt(method.as_str(), Surface::App, &path),
            policy,
            request: TenantRequest {
                tenant: id,
                method: method.as_str().to_owned(),
                surface: Surface::App,
                path,
            },
        };
        match self.inner.guest_ledger.debit(debit).await {
            LedgerAnswer::Debited => Ok(slot),
            LedgerAnswer::Spent(denial) => Err(EdgeError::RateLimited(denial)),
            LedgerAnswer::Unavailable => Err(EdgeError::RateLimitUnavailable),
        }
    }

    /// The preauth bundle. The answer holds the PAT lookup's claim, when this request spent it.
    #[allow(clippy::too_many_arguments)]
    async fn preauth(
        &self,
        head: &RequestHead,
        headers: &HeaderMap,
        table: &CompiledTable,
        location: &routing::Location,
        method: Method,
        path: &str,
        client: IpAddr,
        platform: &Values,
    ) -> Result<Option<pat::LookupClaim>, EdgeError> {
        let (base, with_root, tenant_scoped) = match &location.scope {
            Scope::NotFound => return Ok(None),
            Scope::Tenantless { base, with_root } => (*base, *with_root, false),
            Scope::Tenant { base, .. } => (*base, false, true),
        };
        let view = platform.view();
        let raw = |key: &str| view.effective(key).map(|effective| effective.value.clone());
        let [rules, exempt, login, lookups, burst] = kn_rate::policy::IP_KEYS.map(raw);
        let (Ok(rules), Ok(exempt), Ok(login), Ok(lookups), Ok(burst)) = (rules, exempt, login, lookups, burst) else {
            return Err(EdgeError::RateLimitUnavailable);
        };
        let policy = kn_rate::IpPolicy::read(&rules, &exempt, &login, &lookups, &burst)
            .map_err(|_| EdgeError::RateLimitUnavailable)?;
        if policy.is_unlimited() {
            return Ok(None);
        }
        let rest: Vec<&str> = location.rest.iter().map(String::as_str).collect();
        let found = match table.find(base, tenant_scoped, with_root, &rest, method) {
            Found::Route(route) => Some(route),
            _ => None,
        };
        // A preflight the route's own `route.cors` answers locally spends nothing.
        if found.is_some_and(|route| route.route.cors == Cors::Edge) && cors::is_preflight(&head.method, headers) {
            return Ok(None);
        }
        let surface = if base == Base::Issuer {
            Surface::Issuer
        } else {
            Surface::App
        };
        let login_get = surface == Surface::Issuer
            && matches!(head.method.as_str(), "GET" | "HEAD")
            && rest.as_slice() == ["login"];
        let claim = found.and_then(|route| self.pat_claim(route, location, headers));
        // Kn-dev spec p8/07 C8: a URL client's authorize request spends its own budget.
        let query = head
            .target
            .iter()
            .position(|b| *b == b'?')
            .map(|at| &head.target[at + 1..]);
        let url_client = kn_rate::url_client_request(&head.method, query);
        let facts = PreauthRequest {
            method: head.method.clone(),
            surface,
            path: relative_path(&rest),
            origin_path: path.to_owned(),
            client_ip: client.to_string(),
            login_get,
            pat_lookup: claim.is_some(),
            url_client,
        };
        let keys = kn_rate::preauth_keys(
            &policy,
            &kn_rate::PreauthFacts {
                method: &facts.method,
                surface,
                path: &facts.path,
                origin_path: &facts.origin_path,
                client,
                login_get,
                pat_lookup: facts.pat_lookup,
                url_client,
            },
        );
        if keys.is_empty() {
            return Ok(claim);
        }
        match self.inner.admission.preauth(&keys, &policy.revision(), &facts).await {
            RateAnswer::Allow(_) => Ok(claim),
            RateAnswer::Deny(denial) => Err(EdgeError::RateLimited(denial)),
            RateAnswer::Unavailable => Err(EdgeError::RateLimitUnavailable),
        }
    }

    /// The claim of a PAT lookup this request would make: a PAT on a route that authenticates, in
    /// a tenant the registry knows, not cached and not already being looked up. A cached token
    /// or a refusal without a lookup spends nothing (spec p2/18 → Refused PATs).
    fn pat_claim(
        &self,
        route: &CompiledRoute,
        location: &routing::Location,
        headers: &HeaderMap,
    ) -> Option<pat::LookupClaim> {
        // A match of the `module-routes` handler counts as a route that authenticates a PAT
        // (kn-dev spec p4/06 C10): the tenant's module routes are not known before the tenant is,
        // so a `klt_` token spends `pat-ip` on every module path.
        let module_routes = route.route.target == Target::Handler(Handler::ModuleRoutes);
        if (route.route.auth == Auth::Public && !module_routes) || route.route.kind == Kind::Ws {
            return None;
        }
        let Scope::Tenant { slug, .. } = &location.scope else {
            return None;
        };
        let token = headers.get(AUTHORIZATION).and_then(bearer)?;
        if !token.starts_with(pat::TOKEN_PREFIX) || !pat::is_shape(token) {
            return None;
        }
        let tenant = self.inner.tenants.routable(slug)?;
        self.inner.pats.claim_lookup(tenant.id, &pat::sha256_hex(token))
    }

    /// The postauth bundle: both keys or neither. `None` on an unlimited tenant, and on an exempt
    /// address, which omits the bundle whole (spec p2/18, Admission item 5).
    #[allow(clippy::too_many_arguments)]
    async fn postauth(
        &self,
        tenant: Uuid,
        user: Uuid,
        node: Uuid,
        app: Option<&str>,
        values: &Values,
        platform: &Values,
        client: IpAddr,
        method: &str,
        rest: &[&str],
    ) -> Result<Option<Allowance>, EdgeError> {
        let view = values.view();
        let raw = |key: &str| view.effective(key).map(|effective| effective.value.clone());
        let [per_day, share, burst] = kn_rate::policy::TENANT_KEYS.map(raw);
        let (Ok(per_day), Ok(share), Ok(burst)) = (per_day, share, burst) else {
            return Err(EdgeError::RateLimitUnavailable);
        };
        let policy = kn_rate::TenantPolicy::read(tenant, &per_day, &share, &burst)
            .map_err(|_| EdgeError::RateLimitUnavailable)?;
        // Kn-dev spec p10/15 R17: an `app` token also takes the app budget, when the setting is a
        // number. Core reads the app's own number from its registry (rule 3); the edge only
        // decides that the call is needed, so an unlimited path still makes none.
        let app = match app {
            Some(app) => {
                let default = view
                    .effective(kn_rate::policy::APP_PER_MINUTE)
                    .map_err(|_| EdgeError::RateLimitUnavailable)?;
                kn_rate::policy::app_per_minute(kn_rate::policy::APP_PER_MINUTE, default.value)
                    .map_err(|_| EdgeError::RateLimitUnavailable)?
                    .map(|_| app)
            }
            None => None,
        };
        if (!policy.is_finite() && app.is_none()) || is_exempt(platform, client)? {
            return Ok(None);
        }
        let keys = kn_rate::tenant_keys(&policy, user);
        let request = TenantRequest {
            tenant,
            method: method.to_owned(),
            surface: Surface::App,
            path: relative_path(rest),
        };
        match self
            .inner
            .admission
            .postauth(&keys, &policy.revision(), &request, user, node, app)
            .await
        {
            RateAnswer::Allow(allowance) => Ok(Some(allowance)),
            RateAnswer::Deny(denial) => Err(EdgeError::RateLimited(denial)),
            RateAnswer::Unavailable => Err(EdgeError::RateLimitUnavailable),
        }
    }

    /// An anonymous guest request's tenant view from memory: `None` when the ordinary load applies
    /// (not such a request, or a tenant that would not admit it), the cached values, or on a miss
    /// the refusal it answers at once while one background load warms the view.
    fn cold_guest(&self, route: &Route, tenant: Uuid, anonymous_guest: bool) -> Option<Result<Values, EdgeError>> {
        if !anonymous_guest {
            return None;
        }
        let id = TenantId::from_uuid(tenant).ok()?;
        if let Some(values) = self.inner.settings.cached_tenant(id) {
            return Some(Ok(values));
        }
        let refusal = match self
            .inner
            .tenant_policies
            .guest_gate(&self.inner.policies, route, tenant)
        {
            GuestGate::Refuse => return None,
            GuestGate::Admit => EdgeError::RateLimitUnavailable,
            GuestGate::Closed => EdgeError::ServiceUnavailable { retry_after: Some(1) },
        };
        let claimed = self
            .inner
            .cold_loads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tenant);
        if claimed {
            let edge = self.clone();
            tokio::spawn(async move {
                let _loading = ColdLoad {
                    loads: edge.inner.cold_loads.clone(),
                    tenant,
                };
                edge.tenant_values(tenant).await;
            });
        }
        Some(Err(refusal))
    }

    /// The tenant's values; `None` when its settings layer cannot be read (`503`).
    async fn tenant_values(&self, tenant: Uuid) -> Option<Values> {
        let id = TenantId::from_uuid(tenant).ok()?;
        match self.inner.settings.tenant(id).await {
            Ok(values) => Some(values),
            Err(error) => {
                tracing::warn!(%error, "tenant settings unavailable");
                None
            }
        }
    }

    /// Steps 10–12 on an `optional`, `required` or `guest` route. `Some` when a credential was
    /// verified.
    ///
    /// On a `ws` route the access token comes from exactly one source: `Authorization: Bearer`
    /// or one `kn.bearer.` entry of `Sec-WebSocket-Protocol` (kn-dev spec p2/02 E2); a PAT is
    /// refused before any lookup (E3). On every other route only `Authorization` is read (E4).
    async fn authenticate(
        &self,
        route: &Route,
        tenant: Option<&(String, TenantDoc)>,
        headers: &HeaderMap,
        platform: &Values,
        caller: &Caller<'_>,
    ) -> Result<Option<Verified>, EdgeError> {
        let refused = |reason: &'static str, error: EdgeError| {
            metrics().auth_refused(reason);
            audit::auth_refused(reason, &route.id, tenant.map(|(_, doc)| doc.id));
            error
        };
        let ws = route.kind == Kind::Ws;
        let offered = if ws {
            Offered::read(headers).map_err(|r| refused(r.as_str(), EdgeError::InvalidJwt))?
        } else {
            Offered::default()
        };
        let entry = offered
            .token()
            .map_err(|r| refused(r.as_str(), EdgeError::InvalidJwt))?;
        let mut values = headers.get_all(AUTHORIZATION).iter();
        let token = match (entry, values.next()) {
            (Some(_), Some(_)) => return Err(refused("ws-two-credentials", EdgeError::InvalidJwt)),
            (Some(token), None) => token,
            (None, None) => {
                return match route.auth {
                    Auth::Required => Err(refused("missing", EdgeError::MissingAuthorization)),
                    // `Edge::admit_guest` decides a `guest` route with no credential.
                    Auth::Optional | Auth::Public | Auth::Guest => Ok(None),
                };
            }
            (None, Some(value)) => {
                if values.next().is_some() {
                    return Err(refused("format", EdgeError::BadAuthorizationScheme));
                }
                bearer(value).ok_or_else(|| refused("format", EdgeError::BadAuthorizationScheme))?
            }
        };
        let pat = token.starts_with(pat::TOKEN_PREFIX);
        if pat && (ws || (route.kind == Kind::Sse && route.acts_for.is_none())) {
            // A `ws` route takes access tokens only (kn-dev spec p2/02 E3), and so does an `sse`
            // route (spec p4/06 C10): a stream ends with its access token. An acting `sse` route
            // admits a PAT (kn-dev spec p5/01 C13): its assertion carries `cpid`, and core ends
            // the stream on the `pid.<id>` marker.
            return Err(refused("pat", EdgeError::InvalidJwt));
        }
        let Some((slug, doc)) = tenant else {
            let error = if pat {
                EdgeError::InvalidToken
            } else {
                EdgeError::InvalidJwt
            };
            return Err(refused("tenantless", error));
        };
        let max_stale = platform.u64(REVOCATION_MAX_STALE);
        if max_stale > 0 && self.inner.revocations.staleness() > Duration::from_secs(max_stale) {
            tracing::warn!(route = %route.id, "the revocation view is stale; refusing authenticated requests");
            return Err(EdgeError::ServiceUnavailable { retry_after: Some(1) });
        }
        if pat {
            return self
                .authenticate_pat(route, doc, token, platform, caller)
                .await
                .map(Some);
        }
        let issuer = self.inner.issuer.tenant_issuer(slug);
        let audience = format!("{issuer}/api");
        // Kn-dev spec p8/07 C5: a resource route's own URI, and the prefix of every resource URI
        // of the tenant, for check 6a.
        let public_base = platform.get::<String>(settings::PUBLIC_BASE_URL);
        let resource = resource::of_route(&public_base, slug, route);
        let resource_prefix = resource::tenant_prefix(&public_base, slug);
        let expected = Expected {
            issuer: &issuer,
            audience: &audience,
            resource: resource.as_deref(),
            resource_prefix: resource_prefix.as_deref(),
            tenant: doc.id,
            now: Timestamp::now().as_second(),
            skew: i64::try_from(platform.u64(CLOCK_SKEW)).unwrap_or(0),
            min_refresh: platform.seconds(JWKS_MIN_REFRESH),
        };
        let revocations = &self.inner.revocations;
        let token = jwt::verify(token, &self.inner.jwks, &expected, |key| revocations.is_revoked(key))
            .await
            .map_err(|refusal| {
                if let Some(reason) = refusal.delegated_reason() {
                    metrics().delegated_refused(reason);
                }
                if matches!(refusal, crate::jwt::Refusal::Impersonation) {
                    metrics().impersonation_refused(crate::metrics::IMPERSONATION_MALFORMED);
                }
                refused(refusal.reason(), EdgeError::from_refusal(refusal))
            })?;
        let auth_method = token.auth_method;
        let amr = auth_method.amr();
        let impersonation = token.impersonation;
        let actor = token
            .delegation
            .as_ref()
            .map(|d| d.actor)
            .or(impersonation.map(|i| i.actor));
        if impersonation.is_some() {
            // Kn-dev spec p10/14 R46, R47: a `read-only` token reads only (the edge's half of the
            // double enforcement; core's pipeline refuses the rest), and an impersonation never
            // opens the realtime socket, a stream, or a route that acts for the caller (no
            // assertion names its credential, and it never makes a module act as the target).
            if ws || route.kind == Kind::Sse || route.acts_for.is_some() {
                metrics().impersonation_refused(crate::metrics::IMPERSONATION_MALFORMED);
                return Err(refused("impersonation-stream", EdgeError::AccessDenied));
            }
            if impersonation.is_some_and(|i| i.read_only) && !matches!(caller.method, "GET" | "HEAD" | "OPTIONS") {
                metrics().impersonation_refused(crate::metrics::IMPERSONATION_READ_ONLY);
                return Err(refused("impersonation-read-only", EdgeError::ImpersonationReadOnly));
            }
        }
        if actor.is_some() && impersonation.is_none() && (ws || route.kind == Kind::Sse) {
            // Kn-dev spec p5/01 C12: a delegated token never opens the realtime socket, nor any
            // stream: a stream ends with its credential, and no assertion names a delegated one.
            return Err(refused("delegated-stream", EdgeError::AccessDenied));
        }
        if actor.is_some()
            && (is_module_route(route) || route.target == Target::Handler(Handler::ModuleRoutes))
            && (impersonation.is_some() || !(route.delegated_callers && caller.method == "GET"))
        {
            // Kn-dev spec p5/01 C12: a module never makes another module act for the caller.
            // Every module path, a miss included, is `403` (spec p4/06 C10), except the `GET` of
            // a route that declares `delegatedCallers` (kn-dev spec p8/05 C9, p8/06 R7). Core
            // then admits it only for an install that consented to the route, and never forwards
            // the token.
            return Err(refused("delegated-module-route", EdgeError::AccessDenied));
        }
        let resource_token = token.resource.is_some();
        if auth_method == AuthMethod::App && !resource_token && (route.kind == Kind::Sse || route.acts_for.is_some()) {
            // Kn-dev spec p5/08 C17: an app's user token never opens a stream (but the realtime
            // socket, spec p10/15 R12: core decides from `capp` whether the app admits it) and
            // never makes a module act for the user: no assertion names its credential
            // (kn-service pairs `cjti` with `oidc`, with `app` and `rsrc`, or with `app` and `rk`
            // `ws`). On a
            // resource route an `app` token must be a resource token of that route (kn-dev spec
            // p8/07 C5): check 6a admitted one only there, and every resource route acts for its
            // caller.
            return Err(refused("app-stream", EdgeError::AccessDenied));
        }
        if ws && auth_method == AuthMethod::Service {
            // A module subscribes through its install, never over the realtime socket (kn-dev
            // spec p4/02 C18).
            return Err(refused("service-ws", EdgeError::AccessDenied));
        }
        if token.is_module_principal() && is_module_route(route) {
            // A module reaches another module only through consented ports, never through its
            // routes with its own principal token (kn-dev spec p4/06 C10). A connected app's
            // machine token is `service` too, and is checked like any caller (kn-dev spec p6/02
            // C6): its grants are exactly what an admin gave the app.
            return Err(refused("service-module-route", EdgeError::AccessDenied));
        }
        // Spec 09b X19: a token issued before the tenant's status changed.
        if token.issued_at < doc.status_changed_at.as_second() {
            return Err(refused(Refusal::Revoked.reason(), EdgeError::InvalidJwt));
        }
        self.inner
            .tenant_policies
            .settled(doc.id, platform.millis(settings::TENANT_POLICY_REFRESH_WAIT))
            .await?;
        let delegated = |reason: &'static str, error: EdgeError| {
            if impersonation.is_some() {
                let reason = if reason == DELEGATED_SUBJECT_INACTIVE {
                    crate::metrics::IMPERSONATION_TARGET_INACTIVE
                } else {
                    crate::metrics::IMPERSONATION_ACTOR_INACTIVE
                };
                metrics().impersonation_refused(reason);
            } else {
                metrics().delegated_refused(reason);
            }
            error
        };
        let binding = token.binding;
        let assignment = Some(binding.assignment);
        self.authorize_confirmed_as(doc.id, token.user, assignment, actor, platform, |principal, acting| {
            // Status freshness and route admission use the same authenticated binding epoch.
            if token.issued_at < principal.status_changed_at.as_second() {
                let error = refused(Refusal::Revoked.reason(), EdgeError::InvalidJwt);
                return Err(if actor.is_some() {
                    delegated(DELEGATED_SUBJECT_INACTIVE, error)
                } else {
                    error
                });
            }
            // kn-dev spec p4/02 C23: the principal's type matches how its token was issued. A
            // delegated token's `sub` is an `INTERNAL` or `PORTAL` user (spec p5/01 C14).
            if !auth_method.admits(&principal.user_type) {
                let error = refused(Refusal::AuthMethod.reason(), EdgeError::InvalidJwt);
                return Err(if actor.is_some() {
                    delegated(DELEGATED_SUBJECT_INACTIVE, error)
                } else {
                    error
                });
            }
            // Kn-dev spec p9/02 R25, R34: the token's assignment is live, at its `org_node`, and
            // the token was issued after its cutoff; a delegated token's caller side the same way.
            // Then the interim guard (R28), before the route check.
            if let Err(refusal) = bound(principal, binding, token.issued_at, doc.id, route, caller) {
                let error = match refusal {
                    Bound::Revoked => refused(Refusal::Revoked.reason(), EdgeError::InvalidJwt),
                    Bound::NotEnforced => refused(TREE_GUARD_REASON, EdgeError::OrgNodeNotEnforced),
                };
                return Err(if actor.is_some() && matches!(refusal, Bound::Revoked) {
                    delegated(DELEGATED_SUBJECT_INACTIVE, error)
                } else {
                    error
                });
            }
            let Some(acting) = acting else {
                return self
                    .inner
                    .tenant_policies
                    .check(&self.inner.policies, route, principal, amr);
            };
            if impersonation.is_some() {
                // Kn-dev spec p10/14 R45: `act.sub` is an `ACTIVE` `INTERNAL` principal and the
                // token is not older than its status change; the request is decided as the
                // target (R48), so impersonation adds no permission.
                let inactive = |reason: &'static str| {
                    metrics().impersonation_refused(reason);
                    refused("impersonation-actor-inactive", EdgeError::InvalidJwt)
                };
                let acting = acting.map_err(|error| match error {
                    EdgeError::UserNotActive => inactive(crate::metrics::IMPERSONATION_ACTOR_INACTIVE),
                    other => other,
                })?;
                if acting.user_type != "INTERNAL"
                    || acting.retired_at.is_some()
                    || token.issued_at < acting.status_changed_at.as_second()
                {
                    return Err(inactive(crate::metrics::IMPERSONATION_ACTOR_INACTIVE));
                }
                return self
                    .inner
                    .tenant_policies
                    .check(&self.inner.policies, route, principal, amr);
            }
            // Kn-dev spec p5/01 C14: `act.sub` is an `ACTIVE`, unretired `SERVICE` principal of
            // this tenant, and the token is not older than its status change.
            let acting = match acting {
                Ok(acting) => acting,
                Err(EdgeError::UserNotActive) => {
                    return Err(delegated(
                        DELEGATED_ACTOR_INACTIVE,
                        refused("delegated-actor-inactive", EdgeError::InvalidJwt),
                    ));
                }
                Err(other) => return Err(other),
            };
            if acting.user_type != "SERVICE"
                || acting.retired_at.is_some()
                || token.issued_at < acting.status_changed_at.as_second()
            {
                return Err(delegated(
                    DELEGATED_ACTOR_INACTIVE,
                    refused("delegated-actor-inactive", EdgeError::InvalidJwt),
                ));
            }
            self.inner
                .tenant_policies
                .check_delegated(&self.inner.policies, route, principal, acting)
        })
        .await
        .map_err(|error| match error {
            EdgeError::UserNotActive => {
                let error = refused("user-not-active", error);
                if actor.is_some() {
                    delegated(DELEGATED_SUBJECT_INACTIVE, error)
                } else {
                    error
                }
            }
            other => {
                self.report_denial(caller, route, doc.id, token.user, amr, actor, &other);
                other
            }
        })?;
        Ok(Some(Verified {
            user: token.user,
            binding,
            amr,
            actor,
            read_only: impersonation.is_some_and(|i| i.read_only),
            // A resource token is named by its `exp` and `jti` beside `rsrc` (kn-dev spec p8/07
            // C5); any other `app` token by nothing.
            held: if actor.is_some() {
                Held::Delegated
            } else if auth_method == AuthMethod::App && !resource_token && !ws {
                Held::AppAccessToken {
                    expires_at: token.expires_at,
                    jti: token.jti,
                }
            } else {
                Held::AccessToken {
                    expires_at: token.expires_at,
                    jti: token.jti,
                }
            },
            resource: token.resource,
            app: if auth_method == AuthMethod::App {
                token.client_id
            } else {
                None
            },
        }))
    }

    /// Step 7 under the `module-routes` handler (kn-dev spec p4/06 C9): the derived route of the
    /// tenant's `moduleRoutes` that `rest` and `method` match. `Ok(None)` for a CORS preflight,
    /// which step 8 answers on the platform route before any match.
    ///
    /// A request with no credential is `401` unless a `public` route matches it, so an anonymous
    /// caller learns only a tenant's public routes; it never waits and never drives a call to
    /// core. A miss is `404`, a method miss included. A miss with a credential first verifies
    /// the credential, as a `required` `http` route would, then matches once more (the wait for
    /// a pending refresh may have published the route), then asks core's head once and, behind
    /// it, refreshes and matches a last time.
    #[allow(clippy::too_many_arguments)]
    async fn module_route(
        &self,
        handler: &Route,
        tenant: &(String, TenantDoc),
        head: &RequestHead,
        headers: &HeaderMap,
        rest: &[&str],
        method: Method,
        platform: &Values,
        caller: &Caller<'_>,
    ) -> Result<Option<Route>, ModuleMiss> {
        if cors::is_preflight(&head.method, headers) {
            return Ok(None);
        }
        let id = tenant.1.id;
        let find = || -> Result<Option<Route>, ModuleMiss> {
            match self.inner.tenant_policies.module_routes(id) {
                // No document was ever loaded here: nothing can be matched yet.
                None => Err(ModuleMiss::Refused(EdgeError::ServiceUnavailable {
                    retry_after: Some(1),
                })),
                Some(ModuleRoutes::Refused) => Err(ModuleMiss::Refused(EdgeError::UNAVAILABLE)),
                Some(ModuleRoutes::Served(table)) => Ok(match table.find(Base::Root, true, false, rest, method) {
                    Found::Route(found) => Some(found.route.clone()),
                    Found::MethodNotAllowed(_) | Found::NotFound => None,
                }),
            }
        };
        let found = find()?;
        // An unreadable `Sec-WebSocket-Protocol` counts as a credential: the route's own
        // credential step then refuses it.
        let credential = headers.contains_key(AUTHORIZATION)
            || Offered::read(headers).map_or(true, |offered| !matches!(offered.token(), Ok(None)));
        if !credential {
            return match found {
                Some(route) if route.auth == Auth::Public => Ok(Some(route)),
                _ => {
                    metrics().auth_refused("missing");
                    audit::auth_refused("missing", &handler.id, Some(id));
                    Err(ModuleMiss::Refused(EdgeError::MissingAuthorization))
                }
            };
        }
        if found.is_some() {
            return Ok(found);
        }
        // The miss of a request with a credential. Nothing below runs for a request whose
        // credential does not verify, so no anonymous request drives an `authz-head` call.
        // A WebSocket upgrade may carry its access token as one `kn.bearer.` entry instead of
        // `Authorization` (kn-dev spec p4/06 C10): it is verified as a `ws` route would verify it,
        // so a socket to a route this edge has not loaded yet drives the refresh too.
        let entry = Offered::read(headers).is_ok_and(|offered| matches!(offered.token(), Ok(Some(_))));
        let required = Route {
            auth: Auth::Required,
            kind: if entry { Kind::Ws } else { Kind::Http },
            permission: None,
            ..handler.clone()
        };
        self.authenticate(&required, Some(tenant), headers, platform, caller)
            .await
            .map_err(ModuleMiss::Refused)?;
        if let Some(route) = find()? {
            return Ok(Some(route));
        }
        if self.inner.tenant_policies.confirm_behind(id).await {
            self.inner
                .tenant_policies
                .settled(id, platform.millis(settings::TENANT_POLICY_REFRESH_WAIT))
                .await
                .map_err(ModuleMiss::Refused)?;
            if let Some(route) = find()? {
                return Ok(Some(route));
            }
        }
        Err(ModuleMiss::NotFound)
    }

    /// The metadata URL of the resource route of `tenant`'s document that `rest` and `method`
    /// match (kn-dev spec p8/07 C4), from the document as held: it never waits and never calls
    /// core.
    fn module_challenge(
        &self,
        tenant: &(String, TenantDoc),
        rest: &[&str],
        method: Method,
        platform: &Values,
    ) -> Option<String> {
        let Some(ModuleRoutes::Served(table)) = self.inner.tenant_policies.module_routes(tenant.1.id) else {
            return None;
        };
        let Found::Route(found) = table.find(Base::Root, true, false, rest, method) else {
            return None;
        };
        let base = platform.get::<String>(settings::PUBLIC_BASE_URL);
        resource::of_route(&base, &tenant.0, &found.route).and_then(|uri| resource::metadata_url(&uri))
    }

    /// The RFC 9728 metadata of the resource route `path` names (kn-dev spec p8/07 C3):
    /// `/.well-known/oauth-protected-resource` then the resource URI's path, one trailing `/`
    /// removed. It answers from the tenant document as held: a slug the registry does not hold, a
    /// document not loaded or refused, an unflagged route and a disabled install (no route in the
    /// document) are all `None` (`404`), and nothing waits on, refreshes or calls core, so an
    /// anonymous request drives no `authz-head` call.
    fn protected_resource_metadata(&self, path: &str, platform: &Values) -> Option<Reply> {
        let base = platform.get::<String>(settings::PUBLIC_BASE_URL);
        let (slug, resource_path) = resource::metadata_target(&base, path)?;
        let tenant = self.inner.tenants.routable(slug)?;
        let Some(ModuleRoutes::Served(table)) = self.inner.tenant_policies.module_routes(tenant.id) else {
            return None;
        };
        let resource = table
            .routes()
            .filter_map(|found| resource::of_route(&base, slug, &found.route))
            .find(|uri| resource::has_path(uri, resource_path))?;
        let body = serde_json::json!({
            "resource": resource,
            "authorization_servers": [self.inner.issuer.tenant_issuer(slug)],
            "bearer_methods_supported": ["header"],
        })
        .to_string();
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
        Some(Reply {
            status: StatusCode::OK,
            headers,
            body: Bytes::from(body),
            close: false,
            stamp: Box::default(),
        })
    }

    /// Records the route check's final answer when it is a decision against `user` (kn-dev spec
    /// p2/11 → Edge reports). It runs after confirm-before-deny, so a deny that a refresh turned
    /// around records nothing; a check that could not decide ([`EdgeError::AccessDenied`] for a
    /// Cedar error, [`EdgeError::PolicyUnavailable`] for a snapshot that is not usable) records
    /// nothing either. It never changes or delays the answer (R8).
    #[allow(clippy::too_many_arguments)]
    fn report_denial(
        &self,
        caller: &Caller<'_>,
        route: &Route,
        tenant: Uuid,
        user: Uuid,
        amr: &str,
        actor: Option<Uuid>,
        error: &EdgeError,
    ) {
        let (permission, policy) = match error {
            EdgeError::InsufficientPermissions(permission) => (Some(permission.as_str()), None),
            EdgeError::PolicyDenied(policy) => (None, Some(policy.as_str())),
            _ => return,
        };
        self.inner.reporter.record(
            &Denial {
                tenant,
                user,
                route: &route.id,
                method: caller.method,
                amr,
                actor,
                permission,
                policy,
                client: caller.client,
                user_agent: caller.user_agent,
                request_id: caller.request_id,
            },
            Timestamp::now(),
        );
    }

    /// The principal and route check, with spec p2/14's confirm-before-deny: a deny is asked of
    /// core's durable head first, and a snapshot that is behind it is refreshed and the check is
    /// run once more on the published one. Any other answer, and a deny at the head, stands.
    ///
    /// A check that could not decide ([`EdgeError::PolicyUnavailable`]) is never turned into a
    /// deny: while a refresh is pending it waits for the publication and decides again; when the
    /// snapshot published while the check read it, it decides once more on what is installed now;
    /// anything else (a disconnected transport, a tenant not loaded, a wait of `0`) answers `503`
    /// with `Retry-After: 1`.
    async fn authorize_confirmed(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        platform: &Values,
        mut check: impl FnMut(&crate::principal::Principal) -> Result<(), EdgeError>,
    ) -> Result<(), EdgeError> {
        self.authorize_confirmed_as(tenant, user, assignment, None, platform, |principal, _| {
            check(principal)
        })
        .await
    }

    /// The principals' decision: `user` (read with its credential's `assignment`) alone, or with a
    /// delegated token's `actor`, each through the principal cache under its own invalidation
    /// epoch ([`Principals::authorize_pair`]).
    async fn principal_decision(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        actor: Option<Uuid>,
        platform: &Values,
        check: &mut impl FnMut(
            &crate::principal::Principal,
            Option<Result<&crate::principal::Principal, EdgeError>>,
        ) -> Result<(), EdgeError>,
    ) -> Result<(), EdgeError> {
        let principals = &self.inner.principals;
        match actor {
            None => {
                principals
                    .authorize(tenant, user, assignment, platform, |p| check(p, None))
                    .await
            }
            Some(actor) => {
                principals
                    .authorize_pair(tenant, user, assignment, actor, platform, |p, acting| {
                        check(p, Some(acting))
                    })
                    .await
            }
        }
    }

    /// [`Edge::authorize_confirmed`] with a delegated token's acting principal: `check` gets the
    /// caller and, when `actor` is set, the actor's own validation.
    async fn authorize_confirmed_as(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        actor: Option<Uuid>,
        platform: &Values,
        mut check: impl FnMut(
            &crate::principal::Principal,
            Option<Result<&crate::principal::Principal, EdgeError>>,
        ) -> Result<(), EdgeError>,
    ) -> Result<(), EdgeError> {
        let wait = platform.millis(settings::TENANT_POLICY_REFRESH_WAIT);
        let denied = |answer: &Result<(), EdgeError>| {
            matches!(
                answer,
                Err(EdgeError::AccessDenied | EdgeError::PolicyDenied(_) | EdgeError::InsufficientPermissions(_))
            )
        };
        let policies = &self.inner.tenant_policies;
        let mut first = self
            .principal_decision(tenant, user, assignment, actor, platform, &mut check)
            .await;
        // A config event can close the snapshot again between the wait and the check: an answer
        // taken while a refresh is pending is not a decision, so wait and decide anew. An
        // undecided answer with nothing pending may be a snapshot that published during the
        // check: one more check decides on it, and a second such answer stands as `503`.
        let mut rechecked = false;
        for _ in 0..8 {
            let undecided = matches!(first, Err(EdgeError::PolicyUnavailable));
            if !undecided && !denied(&first) {
                break;
            }
            if policies.refresh_pending(tenant) {
                if wait.is_zero() {
                    break;
                }
                policies.settled(tenant, wait).await?;
                rechecked = false;
            } else if !undecided || rechecked {
                break;
            } else {
                rechecked = true;
            }
            first = self
                .principal_decision(tenant, user, assignment, actor, platform, &mut check)
                .await;
        }
        if denied(&first) && policies.confirm_behind(tenant).await {
            policies.settled(tenant, wait).await?;
            return self
                .principal_decision(tenant, user, assignment, actor, platform, &mut check)
                .await;
        }
        first
    }

    /// Step 10 for a personal access token (kn-dev spec p2/01 → Edge), then the principal and
    /// the route check with `amr` `pat`. The token is never logged; the audit names the reason.
    async fn authenticate_pat(
        &self,
        route: &Route,
        tenant: &TenantDoc,
        token: &str,
        platform: &Values,
        caller: &Caller<'_>,
    ) -> Result<Verified, EdgeError> {
        let refused = |refusal: pat::Refusal, error: EdgeError| {
            metrics().pat_refused(refusal.reason());
            metrics().auth_refused(refusal.audit_reason());
            audit::auth_refused(refusal.audit_reason(), &route.id, Some(tenant.id));
            error
        };
        if !pat::is_shape(token) {
            return Err(refused(pat::Refusal::Shape, EdgeError::InvalidToken));
        }
        let sha256 = pat::sha256_hex(token);
        if self
            .inner
            .revocations
            .view()
            .is_revoked(&kn_revocation::pat_key(&sha256), kn_revocation::now_ms())
        {
            self.inner.pats.evict_hash(&sha256);
            return Err(refused(pat::Refusal::Revoked, EdgeError::TokenRevoked));
        }
        let doc = match self.inner.pats.lookup(tenant.id, &sha256, platform).await {
            Ok(doc) => doc,
            Err(CallError::NotFound) => return Err(refused(pat::Refusal::Unknown, EdgeError::InvalidToken)),
            Err(CallError::Unavailable(_)) => return Err(EdgeError::UNAVAILABLE),
        };
        if doc.expires_at <= Timestamp::now() {
            return Err(refused(pat::Refusal::Expired, EdgeError::TokenExpired));
        }
        self.inner
            .tenant_policies
            .settled(tenant.id, platform.millis(settings::TENANT_POLICY_REFRESH_WAIT))
            .await?;
        // Kn-dev spec p9/02 R24, R25, R34: the PAT acts as its bound assignment, which must be
        // live and at its node, and the PAT created after its cutoff; then the guard (R28).
        let binding = doc.binding();
        let created = doc.created_at.as_second();
        self.authorize_confirmed(
            tenant.id,
            doc.user_id,
            Some(binding.assignment),
            platform,
            |principal| {
                match bound(principal, binding, created, tenant.id, route, caller) {
                    Ok(()) => {}
                    Err(Bound::Revoked) => return Err(refused(pat::Refusal::Revoked, EdgeError::TokenRevoked)),
                    Err(Bound::NotEnforced) => {
                        metrics().auth_refused(TREE_GUARD_REASON);
                        audit::auth_refused(TREE_GUARD_REASON, &route.id, Some(tenant.id));
                        return Err(EdgeError::OrgNodeNotEnforced);
                    }
                }
                self.inner
                    .tenant_policies
                    .check(&self.inner.policies, route, principal, AMR_PAT)
            },
        )
        .await
        .map_err(|error| match error {
            EdgeError::UserNotActive => {
                metrics().auth_refused("user-not-active");
                audit::auth_refused("user-not-active", &route.id, Some(tenant.id));
                error
            }
            other => {
                self.report_denial(caller, route, tenant.id, doc.user_id, AMR_PAT, None, &other);
                other
            }
        })?;
        self.inner.pats.record_use(tenant.id, &sha256);
        Ok(Verified {
            user: doc.user_id,
            binding,
            amr: AMR_PAT,
            actor: None,
            read_only: false,
            held: Held::Pat {
                expires_at: doc.expires_at.as_second(),
                id: doc.id,
            },
            resource: None,
            app: None,
        })
    }

    /// An edge error on a forwarded request, with the plan's response edits.
    fn plan_reply(&self, plan: &ForwardPlan, error: &EdgeError) -> Reply {
        let mut reply = render(error, &plan.request_id, &plan.meta_path, plan.json_api);
        plan.response.apply(&mut reply.headers);
        if plan.close {
            reply.close = true;
        }
        if reply.close {
            reply.headers.insert(CONNECTION, HeaderValue::from_static("close"));
        }
        metrics().request(&plan.route_id, reply.status.as_u16());
        reply
    }

    /// Checks the upstream's response head: a `101` on a route that denies upgrades is `502`.
    pub fn on_upstream_response(
        &self,
        plan: &ForwardPlan,
        status: StatusCode,
        _headers: &HeaderMap,
    ) -> UpstreamVerdict {
        if status == StatusCode::SWITCHING_PROTOCOLS && plan.deny_upgrades {
            audit::request_refused(plan.client, "upstream-101-on-a-route-that-denies-upgrades");
            return UpstreamVerdict::Refuse(self.plan_reply(plan, &EdgeError::UpstreamUnavailable));
        }
        UpstreamVerdict::Pass
    }

    /// The answer to a transport failure before the response started.
    pub fn failure_reply(&self, plan: &ForwardPlan, failure: Failure) -> Reply {
        let error = match failure {
            Failure::ConnectRefused | Failure::Reset => EdgeError::UpstreamUnavailable,
            Failure::ConnectTimeout | Failure::ReadTimeout | Failure::WriteTimeout => EdgeError::UpstreamTimeout,
            Failure::BodyTooLarge => EdgeError::PayloadTooLarge(plan.max_body_bytes),
        };
        self.plan_reply(plan, &error)
    }
}

/// The reason an org-tree guard refusal is logged and counted with (kn-dev spec p9/02 R28).
const TREE_GUARD_REASON: &str = "org-node-not-enforced";

/// Why [`bound`] refused a credential.
#[derive(Clone, Copy, Debug)]
enum Bound {
    /// `401` (`revoked`): the binding is no longer live (kn-dev spec p9/02 R25, R34).
    Revoked,
    /// `403 ORG_NODE_NOT_ENFORCED`: a non-root binding on an operation its tag keeps at the root
    /// (kn-dev spec p9/04 R11).
    NotEnforced,
}

/// The binding checks of a verified credential, inside the principal's decision epoch and before
/// the route check: the principal (read with the credential's assignment) holds a live
/// assignment at `binding`'s node and the credential was issued after its cutoff, then the
/// org-tree guard admits the request by the operation's `x-kn-tree` tag (kn-dev spec p9/04 R11).
fn bound(
    principal: &Principal,
    binding: Binding,
    issued_at: i64,
    tenant: Uuid,
    route: &Route,
    caller: &Caller<'_>,
) -> Result<(), Bound> {
    principal
        .check_binding(binding, issued_at)
        .map_err(|why: BindingRefusal| {
            tracing::debug!(?why, "the credential's binding is not live");
            Bound::Revoked
        })?;
    if crate::tree_guard::admits(
        binding,
        tenant,
        &route.owner,
        route.base,
        caller.verb,
        caller.rest,
        route.tree,
    ) {
        Ok(())
    } else {
        Err(Bound::NotEnforced)
    }
}

enum ModuleMiss {
    /// `404 NOT_FOUND`.
    NotFound,
    /// Any other refusal.
    Refused(EdgeError),
}

/// `true` for a derived module route (kn-dev spec p4/06 C3): its owner is `module:<moduleId>`,
/// and no other owner takes a colon.
fn is_module_route(route: &Route) -> bool {
    route.owner.starts_with("module:")
}

/// `/robots.txt`: `200 text/plain`; `HEAD` gets the headers only.
/// A normalized host without its port (a custom host never carries one).
fn host_name(host: &str) -> &str {
    if host.starts_with('[') {
        return host;
    }
    host.rsplit_once(':').map_or(host, |(name, _)| name)
}

fn robots(method: Method, body: String) -> Reply {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    Reply {
        status: StatusCode::OK,
        headers,
        body: if method == Method::Head {
            Bytes::new()
        } else {
            Bytes::from(body)
        },
        close: false,
        stamp: Box::default(),
    }
}

/// `GET /ui/shell/host.json` on a custom host (kn-dev spec p9/10 C19): `{"slug"}` of the
/// holder, `200 application/json`; `HEAD` gets the headers only.
fn custom_host_document(method: Method, slug: &str) -> Reply {
    let body = serde_json::json!({ "slug": slug }).to_string();
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    Reply {
        status: StatusCode::OK,
        headers,
        body: if method == Method::Head {
            Bytes::new()
        } else {
            Bytes::from(body)
        },
        close: false,
        stamp: Box::default(),
    }
}

/// `/.well-known/apple-app-site-association` (kn-dev spec p8/02 R51): the app ids as universal
/// links on every path and as web credentials, `200 application/json` cached for an hour; `HEAD`
/// gets the headers only. `None` when no app id is set: the caller answers `404`.
fn apple_app_site_association(method: Method, ids: &[String]) -> Option<Reply> {
    if ids.is_empty() {
        return None;
    }
    let body = serde_json::json!({
        "applinks": {"details": [{"appIDs": ids, "components": [{"/": "/*"}]}]},
        "webcredentials": {"apps": ids},
    })
    .to_string();
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    Some(Reply {
        status: StatusCode::OK,
        headers,
        body: if method == Method::Head {
            Bytes::new()
        } else {
            Bytes::from(body)
        },
        close: false,
        stamp: Box::default(),
    })
}

/// A full `reloaded` delivery reaches every settings handler: only the first reloads the
/// settings. A `kn.config.reload` (`kn config refresh`, kn-dev spec p2/41) reaches only its own
/// name's handler, so that one always reloads.
fn skips_settings_reload(delivery: &kn_nats::config::ConfigDelivery, index: usize) -> bool {
    delivery.is_reloaded() && delivery.requested_reload().is_none() && index > 0
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};

    use super::*;
    use crate::errors::{self, JSON, JSON_API};
    use crate::settings::{CORS_ORIGINS, MAX_BODY_BYTES};
    use crate::testing::{self, EdgeBuilder};

    /// kn-dev spec p2/41 R13: `kn config refresh --platform --type setting-platform-values`
    /// reloads the edge's settings, though its handler is not the first settings name; a full
    /// `reloaded` still reloads them once.
    #[test]
    fn a_config_reload_reloads_the_settings_on_its_own_name() {
        use kn_nats::testing::{reloaded_delivery, requested_reload_delivery};
        let requested = requested_reload_delivery("setting-platform-values", None);
        assert!(!skips_settings_reload(&requested, 2));
        assert!(!skips_settings_reload(&reloaded_delivery(), 0));
        assert!(skips_settings_reload(&reloaded_delivery(), 2));
    }

    fn reply(decision: Decision) -> Reply {
        match decision {
            Decision::Reply(reply) => reply,
            other => panic!("not a reply: {other:?}"),
        }
    }

    fn plan(decision: Decision) -> ForwardPlan {
        match decision {
            Decision::Forward(plan) => *plan,
            other => panic!("not forwarded: {other:?}"),
        }
    }

    fn code(reply: &Reply) -> String {
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        body["errors"][0]["code"].as_str().unwrap().to_owned()
    }

    /// A request that fails two steps answers the earlier one.
    #[tokio::test]
    async fn order_is_fixed() {
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(CORS_ORIGINS, json!(["https://allowed.example.test"]));
        builder.layers.set_platform_value(MAX_BODY_BYTES, json!(2048));
        let edge = builder.build_loaded().await;
        let decide = |head: RequestHead, phase: Phase| {
            let edge = edge.clone();
            async move { reply(edge.decide(&head, phase).await) }
        };
        let big = "x".repeat(20_000);
        let cases: Vec<(RequestHead, Phase, u16, &str)> = vec![
            // 1 (framing) before 5 (path).
            (
                testing::head(
                    "POST",
                    "/acme/../x",
                    &[("content-length", "1"), ("transfer-encoding", "chunked")],
                ),
                Phase::Ready,
                400,
                "BAD_REQUEST",
            ),
            // Readiness before 5.
            (
                testing::head("GET", "/acme/../x", &[]),
                Phase::Starting,
                503,
                "SERVICE_UNAVAILABLE",
            ),
            // 3 (Connection nominates an edge header) before 5 (path).
            (
                testing::head("GET", "/acme/../x", &[("connection", "x-request-id")]),
                Phase::Ready,
                400,
                "BAD_REQUEST",
            ),
            // 5: method before path, path before header bytes.
            (
                testing::head("TRACE", "/acme/../x", &[]),
                Phase::Ready,
                405,
                "METHOD_NOT_ALLOWED",
            ),
            (
                testing::head("GET", "/acme/../x", &[("x-big", &big)]),
                Phase::Ready,
                400,
                "INVALID_PATH",
            ),
            // 5 (header bytes) before 6 (tenant).
            (
                testing::head("GET", "/nobody/api/users", &[("x-big", &big)]),
                Phase::Ready,
                431,
                "REQUEST_HEADERS_TOO_LARGE",
            ),
            // 6 (tenant) before 7 (route) and 10 (credential).
            (
                testing::head("DELETE", "/nobody/api/tenants", &[]),
                Phase::Ready,
                404,
                "TENANT_NOT_FOUND",
            ),
            // 7 (route) before 8 (CORS).
            (
                testing::head("POST", "/acme/home", &[("origin", "https://evil.example.test")]),
                Phase::Ready,
                405,
                "METHOD_NOT_ALLOWED",
            ),
            // 8 (CORS) before 9 (body) and 10.
            (
                testing::head(
                    "POST",
                    "/acme/api/users",
                    &[("origin", "https://evil.example.test"), ("content-length", "5000")],
                ),
                Phase::Ready,
                403,
                "FORBIDDEN",
            ),
            // 9 (body) before 10.
            (
                testing::head("POST", "/acme/api/users", &[("content-length", "5000")]),
                Phase::Ready,
                413,
                "PAYLOAD_TOO_LARGE",
            ),
            // 10 (credential) before 11 and 12.
            (
                testing::head("GET", "/acme/api/users", &[]),
                Phase::Ready,
                401,
                "UNAUTHORIZED",
            ),
        ];
        for (head, phase, status, expected) in cases {
            let label = format!("{} {:?}", head.method, audit::loggable_path(&head.target));
            let reply = decide(head, phase).await;
            assert_eq!(reply.status, status, "{label}");
            assert_eq!(code(&reply), expected, "{label}");
        }
        // 11 (principal) before 12 (route check): an inactive user is 401, not 403.
        builder.core.set_principal_permissions(builder.user, &[]);
        let user = builder.core.add_principal(builder.tenant, "INACTIVE", &[]);
        let token = builder.token_with(|c| c["sub"] = json!(user.to_string()));
        let head = testing::head(
            "GET",
            "/acme/api/users",
            &[("authorization", &format!("Bearer {token}"))],
        );
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 401);
        // The authorization follower reloads the changed profile grants. The request
        // must consult this current document even if the principal cache remains warm.
        edge.tenant_policies().load_all().await.unwrap();
        // 12: the active user without API_ACCESS is 403.
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
    }

    /// A public route runs no credential, principal or route-check step (A1).
    #[tokio::test]
    async fn public_route_skips_auth_steps() {
        let builder = EdgeBuilder::new();
        // A policy set that denies everyone, and keys that are down: neither is consulted.
        builder
            .core
            .set_policies(1, "forbid (principal, action == Action::\"route\", resource);");
        let edge = builder.build_loaded().await;
        builder.keys.fail(true);
        let keys = builder.keys.calls();
        let head = testing::head(
            "GET",
            "/acme/home",
            &[("authorization", "Bearer not-even-a-jwt"), ("cookie", "a=b")],
        );
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        assert_eq!(forwarded.route_id, "shell.pages");
        assert_eq!(builder.core.principal_calls(), 0);
        assert_eq!(builder.keys.calls(), keys);
        // Not read, and removed: the route does not forward credentials.
        assert!(forwarded.remove.contains(&AUTHORIZATION) && forwarded.remove.contains(&COOKIE));
        // The assertion carries the tenant only.
        let assertion = forwarded.assertion().unwrap();
        assert_eq!(assertion.split('.').count(), 3);
        // A public route with forwardCredentials keeps them for the upstream.
        let head = testing::head(
            "POST",
            "/acme/token",
            &[
                ("host", "auth.example.test"),
                ("authorization", "Basic c3BhOnNlY3JldA=="),
            ],
        );
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        assert_eq!(forwarded.route_id, "identity.tenant");
        assert!(!forwarded.remove.contains(&AUTHORIZATION));
        assert_eq!(builder.core.principal_calls(), 0);
    }

    /// kn-dev spec p5/19 C25: `/cli/**` forwards to `KN_CLI_URL`. Unset, the route answers as
    /// `KN_SHELL_URL`'s routes do (`503 SERVICE_UNAVAILABLE`); set but down, a refused connection
    /// is `502 UPSTREAM_UNAVAILABLE`.
    #[tokio::test]
    async fn an_unset_kn_cli_url_answers_unavailable() {
        let mut feed = testing::route_feed(2);
        feed["routes"].as_array_mut().unwrap().push(json!({
            "id": "cli.files", "owner": "kn-cli", "base": "root", "tenant": false, "path": "/cli/**",
            "methods": ["GET", "HEAD"], "target": {"service": "kn-cli"}, "auth": "public",
            "responseHeaders": "static"
        }));
        let head = || testing::head("GET", "/cli/manifest.json", &[]);

        let builder = EdgeBuilder::new();
        builder.core.set_routes(feed.clone());
        let edge = builder.build_loaded().await;
        let forwarded = plan(edge.decide(&head(), Phase::Ready).await);
        assert_eq!(forwarded.route_id, "cli.files");
        assert_eq!(forwarded.service, Service::Cli);
        assert_eq!(forwarded.upstream, "127.0.0.1:18085");
        let down = edge.failure_reply(&forwarded, Failure::ConnectRefused);
        assert_eq!(down.status, 502);
        assert_eq!(code(&down), "UPSTREAM_UNAVAILABLE");

        let unset = Upstreams {
            cli: None,
            ..testing::upstreams()
        };
        let builder = EdgeBuilder::new().upstreams(unset);
        builder.core.set_routes(feed);
        let edge = builder.build_loaded().await;
        let refused = reply(edge.decide(&head(), Phase::Ready).await);
        assert_eq!(refused.status, 503);
        assert_eq!(code(&refused), "SERVICE_UNAVAILABLE");
    }

    #[tokio::test]
    async fn notify_contract_forwards_to_notify_with_bound_audience_and_existing_authz() {
        use kn_service::assertion::{AssertionKeys, Verifier};
        let builder = EdgeBuilder::new();
        builder.core.set_routes(testing::notify_route_feed(2));
        builder
            .core
            .set_principal_permissions(builder.user, &["API_ACCESS", "SEND_EMAIL", "VIEW_EMAIL_LOG"]);
        let edge = builder.build_loaded().await;
        for (method, path, route) in [
            ("POST", "/acme/api/notify/email-messages", "notify.email-messages.send"),
            ("GET", "/acme/api/notify/email-messages", "notify.email-messages.list"),
            (
                "GET",
                "/acme/api/notify/email-messages/opaque",
                "notify.email-messages.get",
            ),
            ("GET", "/acme/api/notify/unknown", "notify.api"),
        ] {
            let request = testing::authorized(&builder, method, path, &[]);
            let forward = plan(edge.decide(&request, Phase::Ready).await);
            assert_eq!(forward.route_id, route);
            assert_eq!(forward.service, Service::Notify);
            assert_eq!(forward.upstream, "127.0.0.1:18084");
            let mut headers = request.headers.clone();
            forward.apply_request_headers(&mut headers);
            let keys = AssertionKeys::from_pems([edge.signer().public_key_pem()]).unwrap();
            let verified = Verifier::new(keys.clone(), "kn-notify")
                .verify(&headers, &method.parse().unwrap(), &path.parse().unwrap())
                .unwrap();
            assert_eq!(verified.tenant, builder.tenant);
            assert_eq!(verified.subject, Some(builder.user));
            assert!(
                Verifier::new(keys, "kn-core")
                    .verify(&headers, &method.parse().unwrap(), &path.parse().unwrap())
                    .is_err()
            );
        }
        let request = testing::head("POST", "/acme/api/notify/email-messages", &[]);
        assert_eq!(reply(edge.decide(&request, Phase::Ready).await).status, 401);
        builder.core.set_principal_permissions(builder.user, &["API_ACCESS"]);
        edge.tenant_policies().load_all().await.unwrap();
        edge.principals().drop_tenant(builder.tenant);
        let request = testing::authorized(&builder, "POST", "/acme/api/notify/email-messages", &[]);
        assert_eq!(reply(edge.decide(&request, Phase::Ready).await).status, 403);
        let request = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert_eq!(plan(edge.decide(&request, Phase::Ready).await).service, Service::Core);
    }

    #[tokio::test]
    async fn forwarded_request_headers() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::authorized(
            &builder,
            "GET",
            "/acme/api/users",
            &[
                ("x-request-id", "client-chosen"),
                ("x-forwarded-for", "198.51.100.7"),
                ("x-user-id", "forged"),
                ("x_user_id", "forged"),
                ("traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"),
            ],
        );
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        let mut sent = head.headers.clone();
        forwarded.apply_request_headers(&mut sent);
        let request_id = sent.get("x-request-id").unwrap().to_str().unwrap();
        assert_ne!(request_id, "client-chosen");
        assert_eq!(Uuid::parse_str(request_id).unwrap().get_version_num(), 7);
        // The peer is not a trusted proxy: its X-Forwarded-For is ignored.
        assert_eq!(sent.get("x-forwarded-for").unwrap(), "127.0.0.1");
        assert_eq!(sent.get("x-forwarded-proto").unwrap(), "https");
        assert_eq!(sent.get("x-forwarded-host").unwrap(), testing::APP_HOST);
        assert_eq!(sent.get(HOST).unwrap(), testing::APP_HOST);
        for name in ["x-user-id", "x_user_id", "traceparent", "authorization"] {
            assert!(!sent.contains_key(name), "{name} reached the upstream");
        }
        assert!(sent.contains_key("kn-assertion"));
        assert_eq!(forwarded.upstream, "127.0.0.1:18080");
        assert!(forwarded.deny_upgrades);
        assert!(forwarded.retry_idempotent);
        // The response carries the profile and the request id.
        let mut response = HeaderMap::new();
        response.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        response.insert("etag", HeaderValue::from_static("\"1\""));
        forwarded.response.apply(&mut response);
        assert_eq!(response.get("x-frame-options").unwrap(), "DENY");
        assert_eq!(response.get("etag").unwrap(), "\"1\"");
        assert_eq!(response.get("x-request-id").unwrap(), request_id);
        // The plan's Debug never prints the assertion.
        assert!(!format!("{forwarded:?}").contains(forwarded.assertion().unwrap()));
    }

    /// kn-dev spec p5/17 C2: a forwarded request's stamp names the route, the tenant the route
    /// plan resolved, the verified user and the request id it sends upstream.
    #[tokio::test]
    async fn entry_span_attributes() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users?filter[name]=x", &[]);
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        let stamp = &forwarded.stamp;
        assert_eq!(stamp.tenant, Some(builder.tenant));
        assert_eq!(stamp.user, Some(builder.user));
        assert_eq!(stamp.route.as_deref(), Some(forwarded.route_id.as_str()));
        assert_eq!(stamp.label, forwarded.route_id);
        let mut sent = head.headers.clone();
        forwarded.apply_request_headers(&mut sent);
        assert_eq!(sent.get("x-request-id").unwrap().to_str().unwrap(), stamp.request_id);
    }

    /// C2: the edge's own refusal after the tenant resolved carries the tenant (the request log
    /// shows a tenant its 401s), but no user.
    #[tokio::test]
    async fn edge_refusals_carry_the_tenant() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let refused = reply(
            edge.decide(&testing::head("GET", "/acme/api/users", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(refused.status, 401);
        assert_eq!(refused.stamp.tenant, Some(builder.tenant));
        assert_eq!(refused.stamp.user, None);
        assert!(!refused.stamp.request_id.is_empty());
    }

    /// C2: an unknown slug resolves no tenant, so its refusal is the platform's.
    #[tokio::test]
    async fn unknown_slug_has_no_tenant() {
        let edge = EdgeBuilder::new().build_loaded().await;
        let refused = reply(
            edge.decide(&testing::head("GET", "/nobody/api/users", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(refused.status, 404);
        assert_eq!(refused.stamp.tenant, None);
    }

    /// C1, C2: no header the client sends picks the tenant: only the route plan does.
    #[tokio::test]
    async fn header_never_sets_the_tenant() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let other = Uuid::now_v7().to_string();
        let forged: Vec<(&str, &str)> = vec![
            ("x-tenant-id", &other),
            ("kn-tenant-id", &other),
            ("baggage", "tenant=forged"),
            ("tracestate", "kn=forged"),
        ];
        let unknown = reply(
            edge.decide(&testing::head("GET", "/nobody/api/users", &forged), Phase::Ready)
                .await,
        );
        assert_eq!(unknown.stamp.tenant, None);
        let known = plan(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/api/users", &forged),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(known.stamp.tenant, Some(builder.tenant));
    }

    /// C2: the issuer's tenant paths carry the tenant in both topologies: `/<slug>/…` on the
    /// issuer origin (split) and `/auth/<slug>/…` on the app origin (all-in-one).
    #[tokio::test]
    async fn issuer_paths_are_stamped_all_in_one_and_split() {
        let split = EdgeBuilder::new();
        let edge = split.build_loaded().await;
        let head = testing::head("POST", "/acme/token", &[("host", "auth.example.test")]);
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        assert_eq!(forwarded.route_id, "identity.tenant");
        assert_eq!(forwarded.stamp.tenant, Some(split.tenant));

        let all_in_one = EdgeBuilder::new().issuer("https://app.example.test/auth");
        let edge = all_in_one.build_loaded().await;
        let head = testing::head("POST", "/auth/acme/token", &[]);
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        assert_eq!(forwarded.route_id, "identity.tenant");
        assert_eq!(forwarded.stamp.tenant, Some(all_in_one.tenant));
        let unknown = edge
            .decide(&testing::head("POST", "/auth/nobody/token", &[]), Phase::Ready)
            .await;
        assert_eq!(reply(unknown).stamp.tenant, None);
    }

    /// Kn-dev spec p8/06 R18: a module reads kn-identity at the edge's own address. All-in-one, the
    /// issuer is a path of any host; split, it is the issuer's `Host` at any address. Without them
    /// the same path is the shell's, never kn-identity's.
    #[tokio::test]
    async fn issuer_reads_at_the_edges_own_address() {
        const READ: &str = "/connected-app-grants";
        let split = EdgeBuilder::new();
        let edge = split.build_loaded().await;
        let own = [("host", "kn-edge:8080")];
        let issuer = [("host", "auth.example.test")];
        let path = format!("/acme{READ}");
        let served = plan(
            edge.decide(&testing::authorized(&split, "GET", &path, &issuer), Phase::Ready)
                .await,
        );
        assert!(served.route_id.starts_with("identity."), "{}", served.route_id);
        let shell = plan(
            edge.decide(&testing::authorized(&split, "GET", &path, &own), Phase::Ready)
                .await,
        );
        assert!(!shell.route_id.starts_with("identity."), "{}", shell.route_id);

        let all_in_one = EdgeBuilder::new().issuer("https://app.example.test/auth");
        let edge = all_in_one.build_loaded().await;
        let served = plan(
            edge.decide(
                &testing::authorized(&all_in_one, "GET", &format!("/auth{path}"), &own),
                Phase::Ready,
            )
            .await,
        );
        assert!(served.route_id.starts_with("identity."), "{}", served.route_id);
        let shell = plan(
            edge.decide(&testing::authorized(&all_in_one, "GET", &path, &own), Phase::Ready)
                .await,
        );
        assert!(!shell.route_id.starts_with("identity."), "{}", shell.route_id);
    }

    /// C2: a token of another tenant is refused and names no user on the entry span.
    #[tokio::test]
    async fn foreign_token_adds_no_user() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token_with(|claims| {
            claims["tenant_id"] = json!(Uuid::now_v7().to_string());
        });
        let bearer = format!("Bearer {token}");
        let refused = reply(
            edge.decide(
                &testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(refused.status, 401);
        assert_eq!(refused.stamp.tenant, Some(builder.tenant));
        assert_eq!(refused.stamp.user, None);
    }

    #[tokio::test]
    async fn edge_errors_carry_the_profile_and_request_id() {
        let edge = EdgeBuilder::new().build_loaded().await;
        let reply = reply(
            edge.decide(&testing::head("GET", "/acme/api/users", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(reply.status, 401);
        assert_eq!(reply.headers.get("www-authenticate").unwrap(), "Bearer");
        assert_eq!(reply.headers.get("x-content-type-options").unwrap(), "nosniff");
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(
            reply.headers.get("x-request-id").unwrap().to_str().unwrap(),
            body["errors"][0]["meta"]["requestId"]
        );
        assert_eq!(body["errors"][0]["meta"]["path"], "/api/users");
        assert!(!reply.close);
    }

    /// C5 (2026-11-01 acceptance run): the refusals Pingora makes before any filter get the
    /// edge's envelope, the `api` profile, `X-Request-Id` and `Connection: close`.
    #[tokio::test]
    async fn early_refusals_are_edge_errors() {
        let builder = EdgeBuilder::new();
        builder.layers.set_platform_value(MAX_HEADER_BYTES, json!(8192));
        let edge = builder.build_loaded().await;
        let mut json_api = HeaderMap::new();
        json_api.insert("accept", HeaderValue::from_static("application/vnd.api+json"));
        let mut framing = HeaderMap::new();
        framing.insert("content-length", HeaderValue::from_static("1"));
        framing.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        let empty = HeaderMap::new();
        let head = |target: &'static [u8], headers| EarlyHead {
            version: Version::HTTP_11,
            target,
            headers,
        };
        let client: Option<IpAddr> = Some("203.0.113.9".parse().unwrap());
        // The refusal, the parsed head, then the status, code, `meta.path` and media type.
        type Case<'a> = (EarlyRefusal, Option<EarlyHead<'a>>, u16, &'a str, &'a str, &'a str);
        let cases: Vec<Case<'_>> = vec![
            (
                EarlyRefusal::InvalidHead,
                Some(head(b"http://other.example.test/acme/api/users?q=1", &json_api)),
                400,
                "INVALID_PATH",
                "http://other.example.test/acme/api/users",
                JSON_API,
            ),
            (
                EarlyRefusal::InvalidHead,
                Some(head(b"/acme/api/users", &framing)),
                400,
                "BAD_REQUEST",
                "/acme/api/users",
                JSON_API,
            ),
            (
                EarlyRefusal::InvalidHead,
                Some(head(b"/acme/api/users", &empty)),
                400,
                "BAD_REQUEST",
                "/acme/api/users",
                JSON_API,
            ),
            // Off an API path the media type follows `Accept` (spec p2/40 A24).
            (
                EarlyRefusal::InvalidHead,
                Some(head(b"/acme/records", &empty)),
                400,
                "BAD_REQUEST",
                "/acme/records",
                JSON,
            ),
            // No parsed head: the path is unknown, so JSON:API.
            (EarlyRefusal::InvalidHead, None, 400, "BAD_REQUEST", "", JSON_API),
            (
                EarlyRefusal::HeadTooLarge,
                None,
                431,
                "REQUEST_HEADERS_TOO_LARGE",
                "",
                JSON_API,
            ),
            (
                EarlyRefusal::Connect,
                Some(head(b"app.example.test:443", &empty)),
                405,
                "METHOD_NOT_ALLOWED",
                "app.example.test:443",
                JSON,
            ),
        ];
        for (refusal, early, status, code, path, media) in cases {
            let what = format!("{refusal:?} {early:?}");
            let reply = edge.early_reply(refusal, early, client);
            assert_eq!(reply.status, status, "{what}");
            assert!(reply.close, "{what}");
            assert_eq!(reply.headers.get("connection").unwrap(), "close", "{what}");
            assert_eq!(reply.headers.get("content-type").unwrap(), media, "{what}");
            assert_eq!(
                reply.headers.get("x-content-type-options").unwrap(),
                "nosniff",
                "{what}"
            );
            assert_eq!(reply.headers.get("cache-control").unwrap(), "no-store", "{what}");
            assert!(reply.headers.get("allow").is_none(), "{what}");
            assert!(reply.headers.get("server").is_none(), "{what}");
            let body: Value = serde_json::from_slice(&reply.body).unwrap();
            let error = &body["errors"][0];
            assert_eq!(error["code"], code, "{what}");
            assert_eq!(error["status"], status.to_string(), "{what}");
            assert_eq!(error["meta"]["path"], path, "{what}");
            assert_eq!(
                reply.headers.get("x-request-id").unwrap().to_str().unwrap(),
                error["meta"]["requestId"],
                "{what}"
            );
        }
        let too_large = edge.early_reply(EarlyRefusal::HeadTooLarge, None, None);
        let body: Value = serde_json::from_slice(&too_large.body).unwrap();
        assert_eq!(
            body["errors"][0]["detail"],
            "The request headers are larger than 8192 bytes"
        );
        let connect = edge.early_reply(EarlyRefusal::Connect, None, None);
        let body: Value = serde_json::from_slice(&connect.body).unwrap();
        assert_eq!(body["errors"][0]["detail"], "Method CONNECT is not allowed");
    }

    /// An early refusal of a malformed or oversized head is a security event; one of an
    /// absolute-form target is not (like step 5's `INVALID_PATH`).
    #[tokio::test]
    async fn early_refusals_log_security_events() {
        let edge = EdgeBuilder::new().build_loaded().await;
        let client: Option<IpAddr> = Some("203.0.113.9".parse().unwrap());
        let empty = HeaderMap::new();
        let logs = testing::capture_logs(|| {
            edge.early_reply(EarlyRefusal::InvalidHead, None, client);
            edge.early_reply(EarlyRefusal::HeadTooLarge, None, client);
            edge.early_reply(
                EarlyRefusal::InvalidHead,
                Some(EarlyHead {
                    version: Version::HTTP_11,
                    target: b"http://other.example.test/x",
                    headers: &empty,
                }),
                client,
            );
        });
        assert!(logs.contains("malformed-head"), "{logs}");
        assert!(logs.contains("head-too-large"), "{logs}");
        assert_eq!(logs.matches("request.refused").count(), 2, "{logs}");
    }

    #[tokio::test]
    async fn optional_route_with_an_invalid_token_is_401() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::head("GET", "/acme/api/tenants", &[("authorization", "Bearer broken")]);
        let reply = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(reply.status, 401);
        assert_eq!(
            reply.headers.get("www-authenticate").unwrap(),
            "Bearer error=\"invalid_token\""
        );
    }

    #[tokio::test]
    async fn authorization_scheme_and_pats() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token();
        for (value, detail) in [
            (
                "Basic abc",
                "Invalid Authorization header format. Expected 'Bearer <token>'",
            ),
            (
                "Bearer",
                "Invalid Authorization header format. Expected 'Bearer <token>'",
            ),
            ("Bearer klt_0123456789", "Invalid or expired token"),
        ] {
            let head = testing::head("GET", "/acme/api/users", &[("authorization", value)]);
            let reply = reply(edge.decide(&head, Phase::Ready).await);
            assert_eq!(reply.status, 401, "{value}");
            let body: Value = serde_json::from_slice(&reply.body).unwrap();
            assert_eq!(body["errors"][0]["detail"], detail, "{value}");
        }
        // The scheme is case-insensitive.
        let head = testing::head(
            "GET",
            "/acme/api/users",
            &[("authorization", &format!("bEaReR {token}"))],
        );
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        // Another tenant's token is refused.
        let beta = builder.core.add_tenant("beta", "ACTIVE");
        builder.core.add_principal(beta, "ACTIVE", &["API_ACCESS"]);
        let edge = builder.build_loaded().await;
        let head = testing::head(
            "GET",
            "/beta/api/users",
            &[("authorization", &format!("Bearer {token}"))],
        );
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 401);
    }

    /// Every request header the platform's contracts ask a browser client to send passes the
    /// preflight on the seeded settings, alone and all together (kn-protocol's
    /// `cors-contract.test.mjs` keeps the seed equal to the contracts).
    #[tokio::test]
    async fn preflight_admits_every_contract_header() {
        const HEADERS: [&str; 11] = [
            "Authorization",
            "Content-Type",
            "Accept",
            "Accept-Language",
            "If-Match",
            "If-None-Match",
            "Idempotency-Key",
            "Last-Event-ID",
            "MCP-Protocol-Version",
            "Mcp-Method",
            "Mcp-Name",
        ];
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(CORS_ORIGINS, json!(["https://spa.example.test"]));
        let edge = builder.build_loaded().await;
        let ask = |origin: &'static str, asked: String| {
            let edge = edge.clone();
            async move {
                let head = testing::head(
                    "OPTIONS",
                    "/acme/api/users",
                    &[
                        ("origin", origin),
                        ("access-control-request-method", "POST"),
                        ("access-control-request-headers", &asked),
                    ],
                );
                reply(edge.decide(&head, Phase::Ready).await)
            }
        };
        for asked in HEADERS.iter().map(|h| (*h).to_owned()).chain([HEADERS.join(", ")]) {
            // Browsers send the names in lowercase.
            let answer = ask("https://spa.example.test", asked.to_ascii_lowercase()).await;
            assert_eq!(answer.status, 204, "{asked}");
            let allowed = answer.headers["access-control-allow-headers"].to_str().unwrap();
            let allowed: Vec<&str> = allowed.split(", ").collect();
            for name in asked.to_ascii_lowercase().split(", ") {
                assert!(allowed.contains(&name), "{name} is not in {allowed:?}");
            }
        }
        // The list opens nothing to another origin, and an unlisted header is still refused.
        let evil = ask("https://evil.example.test", "idempotency-key".to_owned()).await;
        assert_eq!(evil.status, 403);
        let unlisted = ask("https://spa.example.test", "idempotency-key, x-tenant-id".to_owned()).await;
        assert_eq!(unlisted.status, 403);
    }

    #[tokio::test]
    async fn preflights() {
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(CORS_ORIGINS, json!(["https://*.example.test"]));
        let edge = builder.build_loaded().await;
        let preflight = [
            ("origin", "https://spa.example.test"),
            ("access-control-request-method", "POST"),
            ("access-control-request-headers", "authorization, content-type"),
        ];
        // An edge-CORS route answers it, with no credential.
        let answered = reply(
            edge.decide(&testing::head("OPTIONS", "/acme/api/users", &preflight), Phase::Ready)
                .await,
        );
        assert_eq!(answered.status, 204);
        assert_eq!(
            answered.headers.get("access-control-allow-origin").unwrap(),
            "https://spa.example.test"
        );
        assert!(answered.headers.get("access-control-allow-credentials").is_none());
        assert_eq!(builder.core.principal_calls(), 0);
        // An upstream-CORS route forwards it, even on a required route.
        let mut headers = preflight.to_vec();
        headers.push(("host", "auth.example.test"));
        let forwarded = plan(
            edge.decide(&testing::head("OPTIONS", "/acme/claim-links", &headers), Phase::Ready)
                .await,
        );
        assert_eq!(forwarded.route_id, "identity.claim-links");
        assert!(forwarded.response.set.get("access-control-allow-origin").is_none());
        // Any other OPTIONS there needs a credential.
        let other = testing::head("OPTIONS", "/acme/claim-links", &[("host", "auth.example.test")]);
        assert_eq!(reply_status(&edge, &other).await, 401);
        // kn-dev spec p5/03 C11: the verification command is an assertion route, not the public
        // `identity.tenant` one, so the edge authenticates it and never forwards it bare.
        let mut headers = preflight.to_vec();
        headers.push(("host", "auth.example.test"));
        let forwarded = plan(
            edge.decide(
                &testing::head("OPTIONS", "/acme/email-verifications", &headers),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(forwarded.route_id, "identity.email-verifications");
        let bare = testing::head("POST", "/acme/email-verifications", &[("host", "auth.example.test")]);
        assert_eq!(reply_status(&edge, &bare).await, 401);
        // An allowed cross-origin request carries the CORS headers, errors included.
        let head = testing::head("GET", "/acme/api/users", &[("origin", "https://spa.example.test")]);
        let reply = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(reply.status, 401);
        assert_eq!(
            reply.headers.get("access-control-allow-origin").unwrap(),
            "https://spa.example.test"
        );
        assert_eq!(reply.headers.get("vary").unwrap(), "Origin");
    }

    #[tokio::test]
    async fn robots_txt_answers_the_live_platform_setting() {
        use kn_nats::config::ConfigChange;
        use kn_nats::testing::config_delivery;
        let builder = EdgeBuilder::new();
        let layers = builder.layers.clone();
        let edge = builder.build_loaded().await;
        let body = "User-agent: test\nAllow: /public";
        layers.set_platform_value(settings::ROBOTS_TXT, json!(body));
        edge.settings()
            .apply(&config_delivery(
                "setting-platform-values",
                None,
                uuid::Uuid::now_v7(),
                ConfigChange::Updated,
            ))
            .await
            .unwrap();
        let get = reply(
            edge.decide(&testing::head("GET", "/robots.txt", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(get.body, body.as_bytes());
        let head = reply(
            edge.decide(&testing::head("HEAD", "/robots.txt", &[]), Phase::Ready)
                .await,
        );
        assert!(head.body.is_empty());
        assert_eq!(head.headers.get(CONTENT_LENGTH).unwrap(), &body.len().to_string());
    }

    #[tokio::test]
    async fn apple_app_site_association_serves_the_platform_app_ids() {
        use kn_nats::config::ConfigChange;
        use kn_nats::testing::config_delivery;
        let path = "/.well-known/apple-app-site-association";
        let builder = EdgeBuilder::new();
        let layers = builder.layers.clone();
        let edge = builder.build_loaded().await;
        // kn-dev spec p8/02 R51: no app id, no file.
        assert_eq!(reply_status(&edge, &testing::head("GET", path, &[])).await, 404);
        let ids = ["ABCDE12345.io.kelta.app", "ABCDE12345.io.kelta.beta"];
        layers.set_platform_value(settings::APPLE_APP_IDS, json!(ids));
        edge.settings()
            .apply(&config_delivery(
                "setting-platform-values",
                None,
                uuid::Uuid::now_v7(),
                ConfigChange::Updated,
            ))
            .await
            .unwrap();
        let get = reply(edge.decide(&testing::head("GET", path, &[]), Phase::Ready).await);
        assert_eq!(get.status, 200);
        assert_eq!(get.headers.get(CONTENT_TYPE).unwrap(), "application/json");
        assert_eq!(get.headers.get(CACHE_CONTROL).unwrap(), "public, max-age=3600");
        let body: serde_json::Value = serde_json::from_slice(&get.body).unwrap();
        assert_eq!(
            body,
            json!({
                "applinks": {"details": [{"appIDs": ids, "components": [{"/": "/*"}]}]},
                "webcredentials": {"apps": ids},
            })
        );
        let head = reply(edge.decide(&testing::head("HEAD", path, &[]), Phase::Ready).await);
        assert!(head.body.is_empty());
        assert_eq!(head.headers.get(CONTENT_LENGTH).unwrap(), &get.body.len().to_string());
    }

    #[tokio::test]
    async fn settings_client_follows_internal_call_timeout() {
        use kn_nats::config::ConfigChange;
        use kn_nats::testing::config_delivery;
        use kn_settings::LayerSource as _;
        use std::sync::atomic::{AtomicU64, Ordering};
        let layers = Arc::new(testing::FakeLayers::default());
        layers.set_platform_value(INTERNAL_CALL_TIMEOUT, json!(100));
        let delay = Arc::new(AtomicU64::new(0));
        let source = layers.clone();
        let wait = delay.clone();
        let app = axum::Router::new().route(
            kn_settings::LAYERS_PATH,
            axum::routing::get(move || {
                let source = source.clone();
                let wait = wait.clone();
                async move {
                    tokio::time::sleep(Duration::from_millis(wait.load(Ordering::Relaxed))).await;
                    axum::Json(source.platform().await.unwrap())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let vars: std::collections::BTreeMap<String, String> = [
            ("NATS_URL", "nats://127.0.0.1:4222".to_owned()),
            ("KN_INTERNAL_TOKEN", testing::INTERNAL_TOKEN.to_owned()),
            ("KELTA_AUTH_ISSUER_URI", "https://auth.example.test".to_owned()),
            ("KN_CORE_URL", base.clone()),
            ("KN_NOTIFY_URL", base.clone()),
            ("KN_IDENTITY_URL", base.clone()),
            ("KN_IDENTITY_INTERNAL_URL", base),
            ("KN_EDGE_ASSERTION_SIGNING_KEY", testing::signing_key_pem()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
        let config = EdgeConfig::from_vars(&vars, crate::bootstrap::Topology::Split).unwrap();
        let edge = Edge::from_config(&config).unwrap();
        edge.settings().settings().load().await.unwrap();
        delay.store(500, Ordering::Relaxed);
        let event = config_delivery(
            "setting-platform-values",
            None,
            uuid::Uuid::now_v7(),
            ConfigChange::Updated,
        );
        assert!(
            edge.settings().apply(&event).await.is_err(),
            "100ms live timeout must bound a500ms response"
        );
        server.abort();
    }

    async fn reply_status(edge: &Edge, head: &RequestHead) -> u16 {
        reply(edge.decide(head, Phase::Ready).await).status.as_u16()
    }

    #[tokio::test]
    async fn robots_and_not_found_handlers() {
        let robots_body = "User-agent: *\nDisallow: /";
        let edge = EdgeBuilder::new().build_loaded().await;
        let get = reply(
            edge.decide(&testing::head("GET", "/robots.txt", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(get.status, 200);
        assert_eq!(get.body, robots_body.as_bytes());
        assert_eq!(get.headers.get(CONTENT_TYPE).unwrap(), "text/plain; charset=utf-8");
        let head = reply(
            edge.decide(&testing::head("HEAD", "/robots.txt", &[]), Phase::Ready)
                .await,
        );
        assert!(head.body.is_empty());
        assert_eq!(
            head.headers.get(CONTENT_LENGTH).unwrap(),
            &robots_body.len().to_string()
        );
        for path in ["/internal/tenants", "/actuator/env", "/api/users"] {
            assert_eq!(
                reply_status(&edge, &testing::head("GET", path, &[])).await,
                404,
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn draining_closes_every_connection() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let reply = reply(
            edge.decide(&testing::head("GET", "/robots.txt", &[]), Phase::Draining)
                .await,
        );
        assert!(reply.close);
        assert_eq!(reply.headers.get(CONNECTION).unwrap(), "close");
        let forwarded = plan(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/api/users", &[]),
                Phase::Draining,
            )
            .await,
        );
        assert!(forwarded.close);
        assert_eq!(forwarded.response.set.get(CONNECTION).unwrap(), "close");
    }

    #[tokio::test]
    async fn upstream_answers_and_failures() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let forwarded = plan(
            edge.decide(
                &testing::authorized(&builder, "POST", "/acme/api/users", &[]),
                Phase::Ready,
            )
            .await,
        );
        assert!(!forwarded.retry_idempotent);
        assert!(matches!(
            edge.on_upstream_response(&forwarded, StatusCode::OK, &HeaderMap::new()),
            UpstreamVerdict::Pass
        ));
        let UpstreamVerdict::Refuse(refused) =
            edge.on_upstream_response(&forwarded, StatusCode::SWITCHING_PROTOCOLS, &HeaderMap::new())
        else {
            panic!("a 101 passed");
        };
        assert_eq!(refused.status, 502);
        assert_eq!(code(&refused), "UPSTREAM_UNAVAILABLE");
        assert_eq!(refused.headers.get("x-content-type-options").unwrap(), "nosniff");
        for (failure, status, close) in [
            (Failure::ConnectRefused, 502, false),
            (Failure::Reset, 502, false),
            (Failure::ConnectTimeout, 504, false),
            (Failure::ReadTimeout, 504, false),
            (Failure::WriteTimeout, 504, false),
            (Failure::BodyTooLarge, 413, true),
        ] {
            let reply = edge.failure_reply(&forwarded, failure);
            assert_eq!((reply.status.as_u16(), reply.close), (status, close), "{failure:?}");
            assert_eq!(
                reply.headers.get("x-request-id").unwrap().to_str().unwrap(),
                forwarded.request_id
            );
        }
    }

    /// The opening handshake of a `ws` route, plus `extra`.
    fn ws_head(extra: &[(&str, &str)]) -> RequestHead {
        let mut headers = vec![
            ("upgrade", "websocket"),
            ("connection", "Upgrade"),
            ("sec-websocket-version", "13"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ];
        headers.extend_from_slice(extra);
        testing::head("GET", "/acme/ws/realtime", &headers)
    }

    fn detail(reply: &Reply) -> String {
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        body["errors"][0]["detail"].as_str().unwrap().to_owned()
    }

    /// kn-dev spec p2/02 E2, E3: one credential, from `Authorization` or one bearer entry.
    #[tokio::test]
    async fn ws_credential_sources() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token();
        let entry = format!("kn.realtime.v1, kn.bearer.{token}");
        let authorization = format!("Bearer {token}");
        // Either source alone is forwarded.
        for extra in [
            vec![("sec-websocket-protocol", entry.as_str())],
            vec![
                ("authorization", authorization.as_str()),
                ("sec-websocket-protocol", "kn.realtime.v1"),
            ],
        ] {
            let forwarded = plan(edge.decide(&ws_head(&extra), Phase::Ready).await);
            assert!(!forwarded.deny_upgrades);
            assert_eq!(forwarded.route_id, "realtime.socket");
        }
        // Neither: the missing-header 401.
        let refused = reply(
            edge.decide(&ws_head(&[("sec-websocket-protocol", "kn.realtime.v1")]), Phase::Ready)
                .await,
        );
        assert_eq!(
            (refused.status.as_u16(), detail(&refused)),
            (401, "Missing Authorization header".into())
        );
        let two = format!("kn.bearer.{token}, kn.realtime.v1, kn.bearer.{token}");
        let pat = "kn.realtime.v1, kn.bearer.klt_0123456789".to_owned();
        let pat_header = "Bearer klt_0123456789".to_owned();
        for extra in [
            // Both sources.
            vec![
                ("authorization", authorization.as_str()),
                ("sec-websocket-protocol", entry.as_str()),
            ],
            // Two bearer entries, here in two headers.
            vec![("sec-websocket-protocol", two.as_str())],
            vec![
                ("sec-websocket-protocol", entry.as_str()),
                ("sec-websocket-protocol", entry.as_str()),
            ],
            // An empty entry.
            vec![("sec-websocket-protocol", "kn.realtime.v1, kn.bearer.")],
            // A PAT, in either source, before any lookup (E3).
            vec![("sec-websocket-protocol", pat.as_str())],
            vec![
                ("authorization", pat_header.as_str()),
                ("sec-websocket-protocol", "kn.realtime.v1"),
            ],
            // A broken token.
            vec![("sec-websocket-protocol", "kn.realtime.v1, kn.bearer.broken")],
        ] {
            let refused = reply(edge.decide(&ws_head(&extra), Phase::Ready).await);
            assert_eq!(refused.status, 401, "{extra:?}");
            assert_eq!(code(&refused), "UNAUTHORIZED");
            assert_eq!(detail(&refused), errors::INVALID_JWT, "{extra:?}");
        }
        assert_eq!(
            builder.core.principal_calls(),
            1,
            "a refused credential looked up no principal"
        );
    }

    /// E4: the bearer entry is never a credential on another route.
    #[tokio::test]
    async fn ws_bearer_entry_is_not_read_on_http_routes() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let entry = format!("kn.bearer.{}", builder.token());
        let head = testing::head("GET", "/acme/api/users", &[("sec-websocket-protocol", entry.as_str())]);
        let refused = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (refused.status.as_u16(), detail(&refused)),
            (401, "Missing Authorization header".into())
        );
    }

    /// E5, E6: the route check and the URL's tenant, as on every route.
    #[tokio::test]
    async fn ws_route_check_and_tenant() {
        let builder = EdgeBuilder::new();
        let beta = builder.core.add_tenant("beta", "ACTIVE");
        builder.core.add_principal(beta, "ACTIVE", &["API_ACCESS"]);
        let edge = builder.build_loaded().await;
        let entry = format!("kn.realtime.v1, kn.bearer.{}", builder.token());
        // Another tenant's URL with acme's token.
        let mut head = ws_head(&[("sec-websocket-protocol", entry.as_str())]);
        head.target = b"/beta/ws/realtime".to_vec();
        let refused = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (refused.status.as_u16(), detail(&refused)),
            (401, errors::INVALID_JWT.into())
        );
        // The root path is no socket: its first segment reads as a slug (C19).
        head.target = b"/ws/realtime".to_vec();
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 404);
        // A user without API_ACCESS.
        builder.core.set_principal_permissions(builder.user, &[]);
        let edge = builder.build_loaded().await;
        let refused = reply(
            edge.decide(&ws_head(&[("sec-websocket-protocol", entry.as_str())]), Phase::Ready)
                .await,
        );
        assert_eq!((refused.status.as_u16(), code(&refused)), (403, "FORBIDDEN".into()));
    }

    /// E7: a bad upgrade is `400` before the credential is read; another method is `405`.
    #[tokio::test]
    async fn ws_upgrade_is_checked_before_the_credential() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let entry = format!("kn.realtime.v1, kn.bearer.{}", builder.token());
        let plain = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[("sec-websocket-protocol", entry.as_str())],
        );
        let mut version = ws_head(&[("sec-websocket-protocol", entry.as_str())]);
        version
            .headers
            .insert("sec-websocket-version", HeaderValue::from_static("8"));
        let mut http10 = ws_head(&[]);
        http10.version = Version::HTTP_10;
        for (head, version_header) in [
            (plain, false),
            (version, true),
            (http10, false),
            (testing::head("GET", "/acme/ws/realtime", &[]), false),
        ] {
            let refused = reply(edge.decide(&head, Phase::Ready).await);
            assert_eq!(refused.status, 400);
            assert_eq!(code(&refused), "BAD_REQUEST");
            assert_eq!(detail(&refused), "WebSocket upgrade required");
            assert_eq!(refused.headers.get("sec-websocket-version").is_some(), version_header);
        }
        assert_eq!(builder.core.principal_calls(), 0, "no credential was read");
        let mut post = ws_head(&[("sec-websocket-protocol", entry.as_str())]);
        post.method = "POST".into();
        let refused = reply(edge.decide(&post, Phase::Ready).await);
        assert_eq!(refused.status, 405);
        // `Allow` is the union of every matching pattern's methods: the ws route's GET, and here
        // the test table's tenant catch-all `shell.pages` (GET, HEAD).
        let allow = refused.headers.get("allow").unwrap().to_str().unwrap();
        assert!(allow.split(", ").any(|m| m == "GET"), "{allow}");
    }

    /// E9, E10: the forwarded handshake: the upgrade, the protocols without the bearer entry,
    /// no extension, no credential.
    #[tokio::test]
    async fn ws_forwarded_handshake() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token();
        let entry = format!("kn.realtime.v1, kn.bearer.{token}");
        let head = ws_head(&[
            ("sec-websocket-protocol", entry.as_str()),
            ("sec-websocket-extensions", "permessage-deflate; client_max_window_bits"),
            ("connection", "keep-alive"),
        ]);
        let forwarded = plan(edge.decide(&head, Phase::Ready).await);
        let mut sent = head.headers.clone();
        forwarded.apply_request_headers(&mut sent);
        assert_eq!(
            sent.get_all("sec-websocket-protocol").iter().collect::<Vec<_>>(),
            ["kn.realtime.v1"]
        );
        assert!(!sent.contains_key("sec-websocket-extensions"));
        assert!(!sent.contains_key("authorization"));
        assert_eq!(sent.get_all("upgrade").iter().collect::<Vec<_>>(), ["websocket"]);
        assert_eq!(sent.get_all("connection").iter().collect::<Vec<_>>(), ["Upgrade"]);
        assert_eq!(sent.get("sec-websocket-key").unwrap(), "dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(sent.get("sec-websocket-version").unwrap(), "13");
        assert_eq!(forwarded.target, b"/acme/ws/realtime");
        for value in sent.values() {
            assert!(
                !value.to_str().unwrap_or_default().contains(&token),
                "the token reached the upstream"
            );
        }
        assert!(!format!("{forwarded:?}").contains(&token));
        // A 101 passes on a ws route.
        assert!(matches!(
            edge.on_upstream_response(&forwarded, StatusCode::SWITCHING_PROTOCOLS, &HeaderMap::new()),
            UpstreamVerdict::Pass
        ));
        // The ws idle timeout bounds the tunnel.
        assert_eq!(forwarded.timeouts.idle, Some(Duration::from_millis(3_600_000)));
    }

    fn assertion_claims(plan: &ForwardPlan) -> Value {
        use base64::Engine as _;
        let payload = plan.assertion().unwrap().split('.').nth(1).unwrap();
        serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap()
    }

    /// kn-dev spec p4/02 C23, C18: a service principal's token reaches core as `amr` `service`;
    /// `session-only`, credential issuance and the realtime socket refuse it; and the principal's
    /// type must match the token's `auth_method` both ways (`401`).
    #[tokio::test]
    async fn a_service_token_is_refused_on_session_only_and_forwarded_as_amr_service() {
        let builder = EdgeBuilder::new();
        let mut feed = testing::route_feed(1);
        feed["routes"].as_array_mut().unwrap().push(json!({
            "id": "core.api.admin.session", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/admin/session/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "API_ACCESS", "tags": ["admin", "session-only"]
        }));
        builder.core.set_routes(feed);
        builder.core.set_principal_type(builder.user, "SERVICE");
        let other = builder.core.add_principal(builder.tenant, "ACTIVE", &["API_ACCESS"]);
        let edge = builder.build_loaded().await;
        let service = |user: Uuid| {
            builder.token_with(|claims| {
                claims["sub"] = json!(user.to_string());
                claims["auth_method"] = json!("service");
                claims["client_id"] = json!("kn-module-host");
                claims["user_type"] = json!("SERVICE");
                claims["scope"] = json!([]);
            })
        };
        let bearer = format!("Bearer {}", service(builder.user));
        let request =
            |method: &str, path: &str, bearer: &str| testing::head(method, path, &[("authorization", bearer)]);

        // An ordinary API route: forwarded, signed as the principal with `amr` `service`.
        let forwarded = plan(
            edge.decide(&request("GET", "/acme/api/users", &bearer), Phase::Ready)
                .await,
        );
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["amr"], "service");
        assert_eq!(claims["sub"], builder.user.to_string());
        assert!(claims.get("cjti").is_none() && claims.get("cexp").is_none());

        // `session-only` and credential issuance admit `oidc` only.
        for (method, path) in [("GET", "/acme/api/admin/session/x"), ("POST", "/acme/api/me/tokens")] {
            let refused = reply(edge.decide(&request(method, path, &bearer), Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        }

        // The realtime socket refuses it (C18).
        let ws = ws_head(&[
            ("authorization", bearer.as_str()),
            ("sec-websocket-protocol", "kn.realtime.v1"),
        ]);
        assert_eq!(
            reply(edge.decide(&ws, Phase::Ready).await).status,
            StatusCode::FORBIDDEN
        );

        // A sign-in token of a `SERVICE` principal, and a service token of an `INTERNAL` one.
        let signed_in = format!("Bearer {}", builder.token());
        let wrong_type = format!("Bearer {}", service(other));
        for bearer in [signed_in, wrong_type] {
            let refused = reply(
                edge.decide(&request("GET", "/acme/api/users", &bearer), Phase::Ready)
                    .await,
            );
            assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
        }
    }

    /// Kn-dev spec p5/01 C12, C14, C18: a delegated token reaches an ordinary API route as `amr`
    /// `delegated` with `act`; `session-only` and credential issuance refuse it by the policies'
    /// `amr != "oidc"`, and the edge refuses it on the realtime socket and on every module path.
    #[tokio::test]
    async fn a_delegated_token_is_refused_on_session_only_module_and_realtime_routes() {
        let builder = EdgeBuilder::new();
        let mut feed = testing::route_feed(1);
        feed["routes"].as_array_mut().unwrap().push(json!({
            "id": "core.api.admin.session", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/admin/session/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "API_ACCESS", "tags": ["admin", "session-only"]
        }));
        builder.core.set_routes(feed);
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::acting_module_routes()));
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.delegated_token_with(actor, |_| {}));
        let request = |method: &str, path: &str| testing::head(method, path, &[("authorization", bearer.as_str())]);

        // An ordinary API route: forwarded as the caller, through the module.
        let forwarded = plan(edge.decide(&request("GET", "/acme/api/users"), Phase::Ready).await);
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["amr"], "delegated");
        assert_eq!(claims["sub"], builder.user.to_string());
        assert_eq!(claims["act"], actor.to_string());
        for absent in ["cexp", "cjti", "cpid"] {
            assert!(claims.get(absent).is_none(), "{absent}");
        }
        assert_eq!((forwarded.amr, forwarded.actor), (Some("delegated"), Some(actor)));
        // kn-service's verifier takes it.
        let keys = kn_service::assertion::AssertionKeys::from_pems([edge.signer().public_key_pem()]).unwrap();
        let mut sent = HeaderMap::new();
        forwarded.apply_request_headers(&mut sent);
        let verified = kn_service::assertion::Verifier::new(keys, "kn-core")
            .verify(
                &sent,
                &http::Method::GET,
                &"/acme/api/users".parse::<http::Uri>().unwrap(),
            )
            .unwrap();
        assert_eq!(verified.amr, Some(kn_service::assertion::Amr::Delegated));
        assert_eq!(verified.actor, Some(actor));

        // `session-only` and credential issuance admit `oidc` only: a policy decision, reported.
        for (method, path) in [("GET", "/acme/api/admin/session/x"), ("POST", "/acme/api/me/tokens")] {
            let refused = reply(edge.decide(&request(method, path), Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        }
        assert!(edge.reporter().open_windows() > 0);

        // The realtime socket: `403` at the edge, from either credential source.
        let entry = format!(
            "kn.realtime.v1, kn.bearer.{}",
            builder.delegated_token_with(actor, |_| {})
        );
        for ws in [
            ws_head(&[
                ("authorization", bearer.as_str()),
                ("sec-websocket-protocol", "kn.realtime.v1"),
            ]),
            ws_head(&[("sec-websocket-protocol", entry.as_str())]),
        ] {
            let refused = reply(edge.decide(&ws, Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN);
        }

        // Every module path: an `http`, an `sse`, an acting route, and a miss.
        for (method, path) in [
            ("GET", "/acme/modules/acc-x/plans"),
            ("GET", "/acme/modules/acc-x/events"),
            ("POST", "/acme/modules/acc-x/act"),
            ("GET", "/acme/modules/acc-x/stream"),
            ("GET", "/acme/modules/acc-x/nothing-here"),
        ] {
            let refused = reply(edge.decide(&request(method, path), Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        }
        // The caller's own sign-in still reaches the module.
        let own = testing::authorized(&builder, "GET", "/acme/modules/acc-x/plans", &[]);
        assert!(matches!(edge.decide(&own, Phase::Ready).await, Decision::Forward(_)));
    }

    /// Kn-dev spec p10/14 R45, R46, R47: an impersonation token reaches an ordinary route as `amr`
    /// `impersonation` with `act` and `ro` (read-only), decided as the target; a write on a
    /// read-only token is `403 IMPERSONATION_READ_ONLY`; `session-only` and credential issuance
    /// refuse it by the policies; the realtime socket and module routes refuse it; an inactive
    /// actor, or an actor that is not `INTERNAL`, is `401`.
    #[tokio::test]
    async fn impersonation_claims_are_checked() {
        let builder = EdgeBuilder::new();
        let mut feed = testing::route_feed(1);
        feed["routes"].as_array_mut().unwrap().push(json!({
            "id": "core.api.admin.session", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/admin/session/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "API_ACCESS", "tags": ["admin", "session-only"]
        }));
        builder.core.set_routes(feed);
        let staff = builder.core.add_principal(builder.tenant, "ACTIVE", &["API_ACCESS"]);
        let gone = builder.core.add_principal(builder.tenant, "SUSPENDED", &["API_ACCESS"]);
        let (service, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let read_only = format!(
            "Bearer {}",
            builder.impersonation_token_with(staff, "read-only", |_| {})
        );
        let write = format!(
            "Bearer {}",
            builder.impersonation_token_with(staff, "read-write", |_| {})
        );
        let request =
            |method: &str, path: &str, bearer: &str| testing::head(method, path, &[("authorization", bearer)]);

        // A read forwards as `impersonation` with `act` and `ro`; kn-service's verifier takes it.
        let forwarded = plan(
            edge.decide(&request("GET", "/acme/api/users", &read_only), Phase::Ready)
                .await,
        );
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["amr"], "impersonation");
        assert_eq!(claims["sub"], builder.user.to_string());
        assert_eq!(claims["act"], staff.to_string());
        assert_eq!(claims["ro"], true);
        let keys = kn_service::assertion::AssertionKeys::from_pems([edge.signer().public_key_pem()]).unwrap();
        let mut sent = HeaderMap::new();
        forwarded.apply_request_headers(&mut sent);
        let verified = kn_service::assertion::Verifier::new(keys, "kn-core")
            .verify(
                &sent,
                &http::Method::GET,
                &"/acme/api/users".parse::<http::Uri>().unwrap(),
            )
            .unwrap();
        assert_eq!(verified.amr, Some(kn_service::assertion::Amr::Impersonation));
        assert!(verified.read_only && verified.actor == Some(staff));

        // R46: a write on a read-only token is refused at the edge; on a read-write one it forwards
        // with no `ro`.
        let refused = reply(
            edge.decide(&request("POST", "/acme/api/users", &read_only), Phase::Ready)
                .await,
        );
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&refused.body).contains("IMPERSONATION_READ_ONLY"));
        let forwarded = plan(
            edge.decide(&request("POST", "/acme/api/users", &write), Phase::Ready)
                .await,
        );
        assert!(assertion_claims(&forwarded).get("ro").is_none());

        // R47: `session-only` and credential issuance refuse it by `amr != "oidc"`; no socket.
        for (method, path) in [("GET", "/acme/api/admin/session/x"), ("POST", "/acme/api/me/tokens")] {
            let refused = reply(edge.decide(&request(method, path, &write), Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        }
        let ws = ws_head(&[
            ("authorization", write.as_str()),
            ("sec-websocket-protocol", "kn.realtime.v1"),
        ]);
        assert_eq!(
            reply(edge.decide(&ws, Phase::Ready).await).status,
            StatusCode::FORBIDDEN
        );

        // R45: a malformed `act` or `mode`, an actor that is inactive or not `INTERNAL`, and a
        // token older than the actor's status change are `401`.
        let bad = [
            builder.impersonation_token_with(staff, "read-only", |c| c["mode"] = json!("admin")),
            builder.impersonation_token_with(staff, "read-only", |c| {
                c["act"] = json!({"sub": staff.to_string(), "act": {"sub": staff.to_string()}});
            }),
            builder.impersonation_token_with(builder.user, "read-only", |_| {}),
            builder.impersonation_token_with(staff, "read-only", |c| {
                c["source"] = json!({"type": "pat", "id": Uuid::now_v7().to_string()});
            }),
            builder.impersonation_token_with(gone, "read-only", |_| {}),
            builder.impersonation_token_with(service, "read-only", |_| {}),
            builder.impersonation_token_with(Uuid::now_v7(), "read-only", |_| {}),
        ];
        for token in bad {
            let bearer = format!("Bearer {token}");
            let refused = reply(
                edge.decide(&request("GET", "/acme/api/users", &bearer), Phase::Ready)
                    .await,
            );
            assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
        }
        // `mode` rides only with `impersonation`.
        let stray = format!("Bearer {}", builder.token_with(|c| c["mode"] = json!("read-only")));
        assert_eq!(
            reply(
                edge.decide(&request("GET", "/acme/api/users", &stray), Phase::Ready)
                    .await
            )
            .status,
            StatusCode::UNAUTHORIZED
        );
    }

    /// Kn-dev spec p8/05 C9, p8/06 R7: a route that declares `delegatedCallers` admits a delegated
    /// token on its `GET` only, forwarded to core as `amr` `delegated` with `act`; its `POST`, and
    /// every module route without the member, stay `403`.
    #[tokio::test]
    async fn delegated_callers_admit_a_delegated_get_only() {
        let builder = EdgeBuilder::new();
        builder.core.set_routes(testing::route_feed(1));
        let file = kn_routes::module::check_value(&json!({
            "formatVersion": 1,
            "routes": [
                {"key": "files", "path": "/files/*", "methods": ["GET", "POST"], "auth": "required",
                 "permission": "API_ACCESS", "delegatedCallers": true},
                {"key": "plain", "path": "/plain", "methods": ["GET"], "auth": "required",
                 "permission": "API_ACCESS"},
            ]
        }))
        .unwrap();
        let routes = serde_json::to_value(kn_routes::module::compile("acc-files", &file)).unwrap();
        builder.core.set_module_routes(builder.tenant, Some(routes));
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.delegated_token_with(actor, |_| {}));
        let request = |method: &str, path: &str| testing::head(method, path, &[("authorization", bearer.as_str())]);

        let forwarded = plan(
            edge.decide(&request("GET", "/acme/modules/acc-files/files/1"), Phase::Ready)
                .await,
        );
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["amr"], "delegated");
        assert_eq!(claims["act"], actor.to_string());
        assert_eq!((forwarded.amr, forwarded.actor), (Some("delegated"), Some(actor)));

        for (method, path) in [
            ("POST", "/acme/modules/acc-files/files/1"),
            ("GET", "/acme/modules/acc-files/plain"),
            ("GET", "/acme/modules/acc-files/nothing-here"),
        ] {
            let refused = reply(edge.decide(&request(method, path), Phase::Ready).await);
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{method} {path}");
        }
    }

    /// An edge whose tenant `acme` serves [`testing::module_routes`].
    async fn with_modules(builder: &EdgeBuilder) -> Edge {
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        builder.build_loaded().await
    }

    fn bearer_of(builder: &EdgeBuilder) -> String {
        format!("Bearer {}", builder.token())
    }

    /// kn-dev spec p4/06 C10: a `required` derived route checks the credential and its permission.
    #[tokio::test]
    async fn a_module_route_checks_its_permission() {
        let builder = EdgeBuilder::new();
        let edge = with_modules(&builder).await;
        let bearer = bearer_of(&builder);
        let checkout = testing::head(
            "POST",
            "/acme/modules/acc-x/checkout-sessions",
            &[("authorization", &bearer)],
        );
        let refused = reply(edge.decide(&checkout, Phase::Ready).await);
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(code(&refused), "FORBIDDEN");
        // `API_ACCESS` alone reaches the route that names it.
        let plans = testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]);
        plan(edge.decide(&plans, Phase::Ready).await);
        // A holder of the permission is forwarded, with the route's body cap.
        let builder = EdgeBuilder::new();
        builder
            .core
            .set_principal_permissions(builder.user, &["API_ACCESS", "ACC_X__CHECKOUT"]);
        let edge = with_modules(&builder).await;
        let bearer = bearer_of(&builder);
        let checkout = testing::head(
            "POST",
            "/acme/modules/acc-x/checkout-sessions",
            &[("authorization", &bearer)],
        );
        let forwarded = plan(edge.decide(&checkout, Phase::Ready).await);
        assert_eq!(forwarded.max_body_bytes, 4096);
        assert_eq!(forwarded.service, Service::Core);
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["sub"], builder.user.to_string());
        // Over the cap: `413` before anything is forwarded.
        let large = testing::head(
            "POST",
            "/acme/modules/acc-x/checkout-sessions",
            &[("authorization", &bearer), ("content-length", "4097")],
        );
        assert_eq!(reply_status(&edge, &large).await, 413);
    }

    /// kn-dev spec p4/06 C9, C10: a socket whose credential is a `kn.bearer.` entry, to a route
    /// this edge has not loaded yet, verifies the entry and refreshes the document behind core's
    /// head, as a request with `Authorization` does; it is never `401` for a missing credential.
    #[tokio::test]
    async fn a_socket_to_a_route_not_loaded_yet_refreshes_with_its_bearer_entry() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        // Another replica applied the install: core's head moves past this edge's document.
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let head = builder.core.bump_tenant_policy(builder.tenant);
        builder.core.set_authz_head(builder.tenant, head);
        let entry = format!("kn.bearer.{}, acc.v1", builder.token());
        let mut socket = ws_head(&[("sec-websocket-protocol", entry.as_str())]);
        socket.target = b"/acme/modules/acc-x/live".to_vec();
        let forwarded = plan(edge.decide(&socket, Phase::Ready).await);
        assert!(!forwarded.deny_upgrades);
        assert_eq!(forwarded.set["sec-websocket-protocol"], "acc.v1");
        assert_eq!(builder.core.authz_head_calls(), 1, "the miss asked core's head once");
    }

    /// kn-dev spec p4/06 C10 (finding M2): preauth sees only `core.modules.routes`, and treats
    /// the handler's match as a route that authenticates a PAT.
    #[tokio::test]
    async fn a_pat_on_a_module_route_spends_pat_ip() {
        use kn_rate::policy::{AUTHORITY_INSTALLED, PAT_LOOKUP_PER_MINUTE};
        use kn_rate::wire::Admission;
        let builder = EdgeBuilder::new();
        builder.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
        builder.layers.set_platform_value(PAT_LOOKUP_PER_MINUTE, json!(5));
        let expires = Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let token = builder.core.add_pat(builder.tenant, builder.user, expires).0;
        let edge = with_modules(&builder).await;
        edge.admission().tick().await;
        let authorization = format!("Bearer {token}");
        // The public route too: the token is never looked up there, and still spends.
        let hook = testing::head(
            "POST",
            "/acme/modules/acc-x/webhooks/stripe",
            &[("authorization", &authorization)],
        );
        plan(edge.decide(&hook, Phase::Ready).await);
        let preauths = |builder: &EdgeBuilder| -> Vec<kn_rate::wire::Preauth> {
            builder
                .core
                .rate_admits()
                .into_iter()
                .filter_map(|admission| match admission {
                    Admission::Preauth(body) => Some(body),
                    _ => None,
                })
                .collect()
        };
        let sent = preauths(&builder);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].pat_lookup);
        assert_eq!(sent[0].path, "/modules/acc-x/webhooks/stripe");
        // A path no route has spends as well: the tenant's set is not known at preauth.
        let miss = testing::head("GET", "/acme/modules/none/x", &[("authorization", &authorization)]);
        assert_eq!(reply_status(&edge, &miss).await, 404);
        assert_eq!(preauths(&builder).len(), 2);
        // An access token spends nothing.
        let plans = testing::head(
            "GET",
            "/acme/modules/acc-x/plans",
            &[("authorization", &bearer_of(&builder))],
        );
        plan(edge.decide(&plans, Phase::Ready).await);
        assert_eq!(preauths(&builder).len(), 2);
    }

    /// kn-dev spec p10/15 R17: an `app` token takes the per-app budget through the one postauth
    /// call, only when `edge.rate-limit.app-per-minute` is a number; an unlimited tenant with the
    /// setting `null` makes no call, and a member's token never carries an app id.
    #[tokio::test]
    async fn an_app_token_asks_core_for_its_budget_only_when_the_setting_is_a_number() {
        use kn_rate::policy::{APP_PER_MINUTE, AUTHORITY_INSTALLED};
        use kn_rate::wire::Admission;
        const CLIENT: &str = "kca_01jz0000000000000000000000";
        let postauths = |builder: &EdgeBuilder| -> Vec<kn_rate::wire::Postauth> {
            builder
                .core
                .rate_admits()
                .into_iter()
                .filter_map(|admission| match admission {
                    Admission::Postauth(body) => Some(body),
                    _ => None,
                })
                .collect()
        };
        let call = |builder: &EdgeBuilder, edge: Edge, member: bool| {
            let token = if member {
                builder.token()
            } else {
                builder.token_with(|claims| {
                    claims["auth_method"] = json!("app");
                    claims["client_id"] = json!(CLIENT);
                })
            };
            async move {
                let head = testing::head(
                    "GET",
                    "/acme/api/users",
                    &[("authorization", &format!("Bearer {token}"))],
                );
                let decision = edge.decide(&head, Phase::Ready).await;
                if let Decision::Reply(refused) = &decision {
                    panic!(
                        "{} refused: {}",
                        if member { "member" } else { "app" },
                        String::from_utf8_lossy(&refused.body)
                    );
                }
            }
        };

        // The setting is `null` (the default) and the tenant unlimited: no call at all.
        let off = EdgeBuilder::new();
        off.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
        let edge = off.build_loaded().await;
        edge.admission().tick().await;
        call(&off, edge, false).await;
        assert!(postauths(&off).is_empty(), "an unlimited path makes no call");

        // A number turns the budget on for an app token: one call, naming the app.
        let on = EdgeBuilder::new();
        on.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
        on.layers.set_platform_value(APP_PER_MINUTE, json!(600));
        let edge = on.build_loaded().await;
        edge.admission().tick().await;
        call(&on, edge, false).await;
        let sent = postauths(&on);
        assert_eq!(sent.len(), 1, "one postauth call");
        assert_eq!(sent[0].app_id.as_deref(), Some(CLIENT));

        // A member's token with the same setting: no app key, and the unlimited tenant no call.
        let member = EdgeBuilder::new();
        member.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
        member.layers.set_platform_value(APP_PER_MINUTE, json!(600));
        let edge = member.build_loaded().await;
        edge.admission().tick().await;
        call(&member, edge, true).await;
        assert!(postauths(&member).is_empty(), "a member token has no app budget");
    }

    /// kn-dev spec p4/06 C10 (finding M5): a module's principal token reaches no derived route.
    #[tokio::test]
    async fn a_service_token_on_a_module_route_is_refused() {
        let builder = EdgeBuilder::new();
        builder.core.set_principal_type(builder.user, "SERVICE");
        let edge = with_modules(&builder).await;
        let bearer = format!(
            "Bearer {}",
            builder.token_with(|claims| {
                claims["auth_method"] = json!("service");
                claims["client_id"] = json!("kn-module-host");
                claims["user_type"] = json!("SERVICE");
                claims["scope"] = json!([]);
            })
        );
        for (method, path) in [
            ("GET", "/acme/modules/acc-x/plans"),
            ("GET", "/acme/modules/acc-x/events"),
        ] {
            let refused = reply(
                edge.decide(
                    &testing::head(method, path, &[("authorization", &bearer)]),
                    Phase::Ready,
                )
                .await,
            );
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
            assert_eq!(code(&refused), "FORBIDDEN", "{path}");
        }
        let mut socket = ws_head(&[("authorization", bearer.as_str())]);
        socket.target = b"/acme/modules/acc-x/live".to_vec();
        assert_eq!(reply_status(&edge, &socket).await, 403);
        // The same token on an ordinary API route is forwarded.
        let api = testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]);
        plan(edge.decide(&api, Phase::Ready).await);
    }

    /// kn-dev spec p6/02 C6: a connected app's machine token (`auth_method` `service`, its own
    /// `client_id`) reaches a module route like any caller, signed `amr` `service`.
    #[tokio::test]
    async fn a_machine_token_reaches_a_module_route() {
        let builder = EdgeBuilder::new();
        builder.core.set_principal_type(builder.user, "SERVICE");
        let edge = with_modules(&builder).await;
        let bearer = format!(
            "Bearer {}",
            builder.token_with(|claims| {
                claims["auth_method"] = json!("service");
                claims["client_id"] = json!("kca_01jz0000000000000000000000");
                claims["user_type"] = json!("SERVICE");
                claims["scope"] = json!(["api"]);
            })
        );
        let forwarded = plan(
            edge.decide(
                &testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(assertion_claims(&forwarded)["amr"], "service");
        // Still never the realtime socket nor a module socket.
        let mut socket = ws_head(&[("authorization", bearer.as_str())]);
        socket.target = b"/acme/modules/acc-x/live".to_vec();
        assert_eq!(reply_status(&edge, &socket).await, 403);
    }

    /// kn-dev spec p4/06 C10: a `public` derived route reads no credential and forwards none;
    /// only the address budgets of preauth apply to it.
    #[tokio::test]
    async fn a_public_module_route_strips_credentials_and_takes_public_admission() {
        use kn_rate::policy::{API_CALLS_PER_DAY, AUTHORITY_INSTALLED, IP_PATH_BUDGETS};
        use kn_rate::wire::Admission;
        let builder = EdgeBuilder::new();
        builder.layers.set_platform_value(AUTHORITY_INSTALLED, json!(true));
        // The operator guide's rule: every tenant's module routes, per client address.
        builder.layers.set_platform_value(
            IP_PATH_BUDGETS,
            json!([{"surface": "app", "pathPrefix": "/modules", "requestsPerMinute": 60, "burst": 10}]),
        );
        builder
            .layers
            .set_tenant_value(builder.tenant, API_CALLS_PER_DAY, json!(1000));
        // A policy set that denies everyone, and keys that are down: neither is consulted.
        builder
            .core
            .set_policies(1, "forbid (principal, action == Action::\"route\", resource);");
        let edge = with_modules(&builder).await;
        edge.admission().tick().await;
        builder.keys.fail(true);
        let hook = testing::head(
            "POST",
            "/acme/modules/acc-x/webhooks/stripe?x=1",
            &[
                ("authorization", "Bearer not-even-a-jwt"),
                ("cookie", "a=b"),
                ("stripe-signature", "t=1,v1=abc"),
            ],
        );
        let forwarded = plan(edge.decide(&hook, Phase::Ready).await);
        assert_eq!(forwarded.service, Service::Core);
        assert_eq!(forwarded.target, b"/acme/modules/acc-x/webhooks/stripe?x=1");
        assert!(forwarded.remove.contains(&AUTHORIZATION) && forwarded.remove.contains(&COOKIE));
        assert!(!forwarded.remove.iter().any(|name| name == "stripe-signature"));
        assert_eq!(builder.core.principal_calls(), 0);
        // The assertion names the tenant and the client address, and no caller.
        let claims = assertion_claims(&forwarded);
        assert!(claims.get("sub").is_none());
        assert_eq!(claims["cip"], "127.0.0.1");
        // One preauth bundle (the address rule), and no tenant bundle.
        let admits = builder.core.rate_admits();
        assert_eq!(admits.len(), 1);
        assert!(matches!(&admits[0], Admission::Preauth(body) if body.path == "/modules/acc-x/webhooks/stripe"));
    }

    /// kn-dev spec p4/06 C10: the edge's own errors under the module prefix are JSON:API error
    /// documents, whatever `Accept` says, and a derived route's carry the `module` profile.
    #[tokio::test]
    async fn module_route_errors_are_json_api() {
        let builder = EdgeBuilder::new();
        let edge = with_modules(&builder).await;
        let bearer = bearer_of(&builder);
        let media = |reply: &Reply| reply.headers[CONTENT_TYPE].to_str().unwrap().to_owned();
        for head in [
            testing::head("GET", "/acme/modules/acc-x/plans", &[("accept", "text/html")]),
            testing::head("GET", "/acme/modules/acc-x/nope", &[("authorization", &bearer)]),
        ] {
            let refused = reply(edge.decide(&head, Phase::Ready).await);
            assert_eq!(media(&refused), "application/vnd.api+json");
            let body: Value = serde_json::from_slice(&refused.body).unwrap();
            assert!(body["errors"][0]["code"].is_string());
        }
        let checkout = testing::head(
            "POST",
            "/acme/modules/acc-x/checkout-sessions",
            &[("authorization", &bearer)],
        );
        let refused = reply(edge.decide(&checkout, Phase::Ready).await);
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(media(&refused), "application/vnd.api+json");
        assert_eq!(
            refused.headers["content-security-policy"],
            "sandbox; default-src 'none'; frame-ancestors 'none'"
        );
    }

    /// kn-dev spec p4/06 C10 (finding m9): an anonymous call of a `public` route is not the
    /// tenant's use of the API.
    #[tokio::test]
    async fn only_required_module_routes_are_counted() {
        let builder = EdgeBuilder::new();
        let edge = with_modules(&builder).await;
        let bearer = bearer_of(&builder);
        let plans = testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]);
        plan(edge.decide(&plans, Phase::Ready).await);
        assert_eq!(edge.api_calls().pending(), 1);
        let hook = testing::head("POST", "/acme/modules/acc-x/webhooks/stripe", &[]);
        plan(edge.decide(&hook, Phase::Ready).await);
        let refused = testing::head("GET", "/acme/modules/acc-x/plans", &[]);
        assert_eq!(reply_status(&edge, &refused).await, 401);
        let miss = testing::head("GET", "/acme/modules/acc-x/nope", &[("authorization", &bearer)]);
        assert_eq!(reply_status(&edge, &miss).await, 404);
        assert_eq!(edge.api_calls().pending(), 1);
    }

    /// kn-dev spec p4/06 C10: an `sse` route takes access tokens only, and its assertion carries
    /// the token's `exp` and `jti`, as a `ws` route's does; a `ws` derived route is admitted as
    /// the realtime socket is.
    #[tokio::test]
    async fn an_sse_route_refuses_a_pat_and_signs_cexp_and_cjti() {
        let builder = EdgeBuilder::new();
        let expires = Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let pat = builder.core.add_pat(builder.tenant, builder.user, expires).0;
        let edge = with_modules(&builder).await;
        let with_pat = testing::head(
            "GET",
            "/acme/modules/acc-x/events",
            &[("authorization", &format!("Bearer {pat}"))],
        );
        assert_eq!(reply_status(&edge, &with_pat).await, 401);
        assert_eq!(builder.core.pat_calls(), 0, "no lookup");
        let token = builder.token();
        let events = testing::head(
            "GET",
            "/acme/modules/acc-x/events",
            &[("authorization", &format!("Bearer {token}")), ("last-event-id", "7")],
        );
        let forwarded = plan(edge.decide(&events, Phase::Ready).await);
        let claims = assertion_claims(&forwarded);
        assert!(claims["cexp"].is_i64());
        assert!(claims["cjti"].is_string());
        assert!(forwarded.deny_upgrades);
        // The edge's idle timeout sits above core's stream limits (C3).
        assert_eq!(forwarded.timeouts.idle, Some(Duration::from_millis(86_400_000)));
        // An `http` derived route carries neither claim.
        let plans = testing::head(
            "GET",
            "/acme/modules/acc-x/plans",
            &[("authorization", &format!("Bearer {token}"))],
        );
        let claims = assertion_claims(&plan(edge.decide(&plans, Phase::Ready).await));
        assert!(claims.get("cexp").is_none() && claims.get("cjti").is_none());
        // The socket: the credential from a `kn.bearer.` entry, the upgrade allowed, the claims
        // signed, the bearer entry never forwarded.
        let entry = format!("kn.bearer.{token}, acc.v1");
        let mut socket = ws_head(&[("sec-websocket-protocol", entry.as_str())]);
        socket.target = b"/acme/modules/acc-x/live".to_vec();
        let forwarded = plan(edge.decide(&socket, Phase::Ready).await);
        assert!(!forwarded.deny_upgrades);
        assert!(assertion_claims(&forwarded)["cjti"].is_string());
        assert_eq!(forwarded.set["sec-websocket-protocol"], "acc.v1");
        // Not an upgrade: refused before the credential.
        let plain = testing::head(
            "GET",
            "/acme/modules/acc-x/live",
            &[("authorization", &format!("Bearer {token}"))],
        );
        assert_eq!(reply_status(&edge, &plain).await, 400);
    }

    #[tokio::test]
    async fn stale_revocation_view_is_503_with_retry_after() {
        let builder = EdgeBuilder::new();
        builder.layers.set_platform_value(REVOCATION_MAX_STALE, json!(1));
        let edge = builder.build_loaded().await;
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        let reply = reply(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/api/users", &[]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(reply.status, 503);
        assert_eq!(reply.headers.get("retry-after").unwrap(), "1");
        // Anonymous requests are not affected.
        assert!(matches!(
            edge.decide(&testing::head("GET", "/acme/api/tenants", &[]), Phase::Ready)
                .await,
            Decision::Forward(_)
        ));
    }

    /// Gate diagnostic 2: core timed out while the edge learned a slug it did not hold, and the
    /// edge answered `404 TENANT_NOT_FOUND` for a tenant that exists. No answer from core is
    /// `503` with `Retry-After: 1`, never a `404`; core's confirmed not-found stays `404`.
    #[tokio::test]
    async fn a_core_failure_while_learning_a_slug_is_503_never_404() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        builder.core.add_tenant("beta", "ACTIVE");
        builder.core.fail_endpoint("tenants", true);
        let head = testing::head("GET", "/beta/api/tenants", &[]);
        let answer = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (answer.status.as_u16(), code(&answer).as_str()),
            (503, "SERVICE_UNAVAILABLE")
        );
        assert_eq!(answer.headers.get("retry-after").unwrap(), "1");
        builder.core.fail_endpoint("tenants", false);
        let head = testing::head("GET", "/gamma/api/tenants", &[]);
        let answer = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (answer.status.as_u16(), code(&answer).as_str()),
            (404, "TENANT_NOT_FOUND")
        );
    }

    #[tokio::test]
    async fn suspended_tenant_is_404_after_the_handler() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        builder.core.set_tenant_status(builder.tenant, "SUSPENDED");
        let head = testing::head("GET", "/acme/api/tenants", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let dispatcher = edge.dispatcher();
        dispatcher
            .deliver(kn_nats::testing::config_delivery(
                TENANTS,
                None,
                builder.tenant,
                kn_nats::config::ConfigChange::Updated,
            ))
            .await
            .unwrap();
        let reply = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (reply.status.as_u16(), code(&reply).as_str()),
            (404, "TENANT_NOT_FOUND")
        );
    }

    #[tokio::test]
    async fn listener_settings_come_from_the_settings() {
        let builder = EdgeBuilder::new().proxy_required();
        builder
            .layers
            .set_platform_value(settings::PROXY_SENDERS, json!(["10.0.0.0/8"]));
        let edge = builder.build_loaded().await;
        let listener = edge.listener_settings();
        assert_eq!(listener.proxy_protocol, ProxyProtocol::Required);
        assert_eq!(listener.proxy_senders, vec![Cidr::parse("10.0.0.0/8").unwrap()]);
        assert_eq!(listener.max_connections, 10_000);
        assert_eq!(listener.header_read, Duration::from_millis(10_000));
        assert_eq!(listener.max_header_bytes, 16_384);
    }

    /// Spec p2/06 → Usage: each forwarded API call counts once for the URL's tenant and UTC day;
    /// a refused request and a page request do not.
    #[tokio::test]
    async fn forwarded_api_calls_are_counted() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let token = builder.token();
        let bearer = format!("Bearer {token}");
        let api = testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]);
        assert!(matches!(edge.decide(&api, Phase::Ready).await, Decision::Forward(_)));
        assert!(matches!(edge.decide(&api, Phase::Ready).await, Decision::Forward(_)));
        let refused = testing::head("GET", "/acme/api/users", &[]);
        assert_eq!(reply(edge.decide(&refused, Phase::Ready).await).status, 401);
        let page = testing::head("GET", "/acme/home", &[("authorization", &bearer)]);
        let _ = edge.decide(&page, Phase::Ready).await;
        assert_eq!(edge.api_calls().pending(), 2);
        assert_eq!(edge.api_calls().report().await, 0);
        let reports = builder.core.quota_usage_reports();
        assert_eq!(reports.len(), 1);
        let entry = &reports[0].entries[0];
        assert_eq!(reports[0].entries.len(), 1);
        assert_eq!(entry.amount, 2);
        assert_eq!(entry.key, crate::usage::API_CALLS_QUOTA);
        assert_eq!(entry.period_start, crate::usage::day_of(Timestamp::now()));
    }

    fn synthetic_route(builder: &EdgeBuilder) {
        let mut feed = testing::route_feed(2);
        let route = feed["routes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|route| route["id"] == "core.api")
            .unwrap();
        route["permission"] = serde_json::json!("SYNTHETIC_ROUTE");
        builder.core.set_routes(feed);
        builder
            .core
            .set_principal_permissions(builder.user, &["API_ACCESS", "SYNTHETIC_ROUTE"]);
    }

    #[tokio::test]
    async fn pipeline_uses_current_tenant_grants_with_a_warm_authenticated_principal() {
        let builder = EdgeBuilder::new();
        synthetic_route(&builder);
        let edge = builder.build_loaded().await;
        let principal = builder
            .core
            .bound_principal(builder.tenant, builder.user)
            .await
            .unwrap();
        let profile = principal.profile_id.unwrap();
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let calls = builder.core.principal_calls();
        builder.core.set_tenant_policy_document(
            builder.tenant,
            crate::tenant_policies::test_document(
                builder.tenant,
                100,
                std::collections::BTreeMap::from([(profile, ["API_ACCESS".to_owned()].into())]),
            ),
        );
        edge.tenant_policies().invalidate(builder.tenant, 100).unwrap();
        edge.tenant_policies().reload(builder.tenant).await.unwrap();
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 403);
        assert_eq!(
            builder.core.principal_calls(),
            calls,
            "tenant refresh must not turn into a per-user request RPC"
        );
        builder.core.set_tenant_policy_document(
            builder.tenant,
            crate::tenant_policies::test_document(
                builder.tenant,
                101,
                std::collections::BTreeMap::from([(profile, ["SYNTHETIC_ROUTE".to_owned()].into())]),
            ),
        );
        edge.tenant_policies().invalidate(builder.tenant, 101).unwrap();
        edge.tenant_policies().reload(builder.tenant).await.unwrap();
        assert_eq!(
            reply(edge.decide(&head, Phase::Ready).await).status,
            403,
            "object/route grants cannot bypass current API_ACCESS"
        );
        assert_eq!(builder.core.principal_calls(), calls);
        // Observed transport loss: nothing to wait for, so admission closes at once, with the
        // retryable 503 of a check that cannot decide, never an allow.
        edge.tenant_policies().set_test_connected(false);
        edge.invalidate_authorization();
        let closed = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(closed.status, 503, "observed loss closes otherwise warm admission");
        assert_eq!(closed.headers.get("retry-after").unwrap(), "1");
    }

    fn route_policy_event() -> kn_nats::config::ConfigDelivery {
        kn_nats::testing::config_delivery(
            EDGE_ROUTE_POLICIES,
            None,
            Uuid::now_v7(),
            kn_nats::config::ConfigChange::Updated,
        )
    }

    /// Spec p2/14 → Platform route-policy change: the set a tenant document never reads costs one
    /// fetch, whatever the tenant count. No tenant reloads, and the caches stay warm.
    #[tokio::test]
    async fn route_policy_event_leaves_tenant_snapshots_and_caches_open() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let installed = edge.tenant_policies().version(builder.tenant);
        let (documents, principals, tenants) = (
            builder.core.tenant_policy_calls(),
            builder.core.principal_calls(),
            builder.core.tenant_calls(),
        );
        builder.core.set_policies(2, testing::SEEDED_POLICIES);
        let (observed, release) = builder.core.pause_next_policies();
        let dispatcher = edge.dispatcher();
        let event = tokio::spawn(async move { dispatcher.deliver(route_policy_event()).await });
        observed.notified().await;
        let (deciding, waiting) = (edge.clone(), head.clone());
        let request = tokio::spawn(async move { deciding.decide(&waiting, Phase::Ready).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!request.is_finished(), "no decision without a platform set");
        assert_eq!(edge.tenant_policies().version(builder.tenant), installed);
        release.notify_one();
        assert!(matches!(request.await.unwrap(), Decision::Forward(_)));
        event.await.unwrap().unwrap();
        assert_eq!(edge.policies().current().unwrap().version(), 2);
        assert_eq!(builder.core.tenant_policy_calls(), documents, "no tenant reloaded");
        assert_eq!(builder.core.principal_calls(), principals, "the principal stays cached");
        assert_eq!(builder.core.tenant_calls(), tenants);
    }

    /// C5: the set being replaced never answers once its change is observed: a request in the
    /// window sees the new `forbid`, and one that outlasts the wait is `503`, never an allow.
    #[tokio::test]
    async fn route_policy_event_waits_and_decides_on_the_new_set_never_the_old() {
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(settings::TENANT_POLICY_REFRESH_WAIT, json!(100));
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        builder
            .core
            .set_policies(2, "forbid (principal, action == Action::\"route\", resource);");
        let (observed, release) = builder.core.pause_next_policies();
        let dispatcher = edge.dispatcher();
        let event = tokio::spawn(async move { dispatcher.deliver(route_policy_event()).await });
        observed.notified().await;
        let expired = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(expired.status, 503);
        assert_eq!(expired.headers.get("retry-after").unwrap(), "1");
        let (deciding, waiting) = (edge.clone(), head.clone());
        let request = tokio::spawn(async move { deciding.decide(&waiting, Phase::Ready).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        release.notify_one();
        assert_eq!(reply(request.await.unwrap()).status, 403);
        event.await.unwrap().unwrap();
    }

    /// The negative path: a platform set that cannot be fetched, is refused or is older than the
    /// installed one is a lost follower. Every tenant stays closed, with `503` and never the old
    /// set, until `reloaded` loads everything again.
    #[tokio::test]
    async fn route_policy_event_failed_fetch_closes_every_tenant_until_reloaded() {
        for failure in ["fetch", "refused", "older"] {
            let builder = EdgeBuilder::new();
            builder
                .layers
                .set_platform_value(settings::TENANT_POLICY_REFRESH_WAIT, json!(20));
            builder.core.set_policies(2, testing::SEEDED_POLICIES);
            let edge = builder.build_loaded().await;
            let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
            assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
            match failure {
                "fetch" => builder.core.fail_endpoint("policies", true),
                "refused" => builder.core.set_policies(3, "not cedar"),
                _ => builder.core.set_policies(1, testing::SEEDED_POLICIES),
            }
            assert!(
                edge.dispatcher().deliver(route_policy_event()).await.is_err(),
                "{failure}"
            );
            assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 503, "{failure}");
            builder.core.fail_endpoint("policies", false);
            builder.core.set_policies(3, testing::SEEDED_POLICIES);
            // A fetch that works again reopens nothing by itself: only the full reload does.
            assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 503, "{failure}");
            let documents = builder.core.tenant_policy_calls();
            edge.dispatcher()
                .deliver(kn_nats::testing::reloaded_delivery())
                .await
                .unwrap();
            assert!(builder.core.tenant_policy_calls() > documents, "{failure}");
            assert!(
                matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)),
                "{failure}"
            );
        }
    }

    /// A wait of `0` and a disconnected transport keep their immediate answer in the window: the
    /// retryable `503` of a check that cannot decide, never the old set and never a `403`.
    #[tokio::test]
    async fn route_policy_event_without_a_wait_is_503_at_once() {
        for disconnect in [false, true] {
            let builder = EdgeBuilder::new();
            if !disconnect {
                builder
                    .layers
                    .set_platform_value(settings::TENANT_POLICY_REFRESH_WAIT, json!(0));
            }
            let edge = builder.build_loaded().await;
            let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
            assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
            builder.core.set_policies(2, testing::SEEDED_POLICIES);
            let (observed, release) = builder.core.pause_next_policies();
            let dispatcher = edge.dispatcher();
            let event = tokio::spawn(async move { dispatcher.deliver(route_policy_event()).await });
            observed.notified().await;
            if disconnect {
                edge.tenant_policies().set_test_connected(false);
            }
            let started = tokio::time::Instant::now();
            let answer = reply(edge.decide(&head, Phase::Ready).await);
            assert_eq!(answer.status, 503, "disconnect: {disconnect}");
            assert_eq!(answer.headers.get("retry-after").unwrap(), "1");
            assert!(started.elapsed() < Duration::from_secs(1), "no wait");
            release.notify_one();
            let _ = event.await.unwrap();
        }
    }

    /// The backstop's `reloaded` runs beside the event, in either order. The stuck state is a
    /// reload that failed (a backstop brings no retry before its next tick) beside an event that
    /// succeeded (a failed delivery would bring `reloaded`): it must not happen.
    #[tokio::test]
    async fn route_policy_event_and_backstop_overlap_cannot_strand_admission() {
        for backstop_first in [true, false] {
            let builder = EdgeBuilder::new();
            let edge = builder.build_loaded().await;
            builder.core.set_policies(2, testing::SEEDED_POLICIES);
            let (observed, release) = builder.core.pause_next_policies();
            let (first, second) = if backstop_first {
                (kn_nats::testing::reloaded_delivery(), route_policy_event())
            } else {
                (route_policy_event(), kn_nats::testing::reloaded_delivery())
            };
            let dispatcher = edge.dispatcher();
            let first = tokio::spawn(async move { dispatcher.deliver(first).await });
            observed.notified().await;
            let dispatcher = edge.dispatcher();
            let second = tokio::spawn(async move { dispatcher.deliver(second).await });
            tokio::time::sleep(Duration::from_millis(20)).await;
            release.notify_one();
            let (first, second) = (first.await.unwrap(), second.await.unwrap());
            let (backstop, event) = if backstop_first {
                (first, second)
            } else {
                (second, first)
            };
            assert!(
                backstop.is_ok() || event.is_err(),
                "backstop first: {backstop_first}, backstop {backstop:?}, event {event:?}"
            );
        }
    }

    /// The route check through [`Edge::authorize_confirmed`] for the builder's user, with
    /// `script` deciding each call: `Some` answers for the check, `None` runs the real one.
    async fn confirmed(
        edge: &Edge,
        builder: &EdgeBuilder,
        mut script: impl FnMut(usize) -> Option<Result<(), EdgeError>>,
    ) -> (Result<(), EdgeError>, usize) {
        let route = testing::route("core.api", "/api/**");
        let platform = edge.inner.settings.platform();
        let mut calls = 0;
        let answer = edge
            .authorize_confirmed(
                builder.tenant,
                builder.user,
                Some(builder.core.root_assignment(builder.user)),
                &platform,
                |principal| {
                    calls += 1;
                    script(calls).unwrap_or_else(|| {
                        edge.tenant_policies()
                            .check(edge.policies(), &route, principal, AMR_OIDC)
                    })
                },
            )
            .await;
        (answer, calls)
    }

    /// Gate 42808228438 (split): the check read a closed snapshot that published before the
    /// pipeline looked again. Nothing was pending by then, so the deny taken on the closed
    /// snapshot stood as `403`. An undecided answer is checked once more, on the installed one.
    #[tokio::test]
    async fn a_snapshot_published_during_the_check_is_decided_again() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (answer, calls) = confirmed(&edge, &builder, |call| {
            (call == 1).then_some(Err(EdgeError::PolicyUnavailable))
        })
        .await;
        assert_eq!((answer, calls), (Ok(()), 2));
        // The same race, ending in a revoke: the second check decides, and its deny is a `403`.
        builder.core.set_principal_permissions(builder.user, &[]);
        edge.tenant_policies().load_all().await.unwrap();
        let (answer, calls) = confirmed(&edge, &builder, |call| {
            (call == 1).then_some(Err(EdgeError::PolicyUnavailable))
        })
        .await;
        assert_eq!(answer, Err(EdgeError::InsufficientPermissions("API_ACCESS".into())));
        assert_eq!(calls, 2);
    }

    /// An undecided answer with nothing pending (a lost transport, a tenant not loaded here) is
    /// checked once more, then answers `503`: no loop, no wait, no `403`, no allow.
    #[tokio::test]
    async fn an_undecided_check_with_nothing_pending_is_503_after_one_more_check() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (answer, calls) = confirmed(&edge, &builder, |_| Some(Err(EdgeError::PolicyUnavailable))).await;
        assert_eq!((answer, calls), (Err(EdgeError::PolicyUnavailable), 2));
        edge.tenant_policies().set_test_connected(false);
        let started = tokio::time::Instant::now();
        let (answer, calls) = confirmed(&edge, &builder, |_| None).await;
        assert_eq!((answer, calls), (Err(EdgeError::PolicyUnavailable), 2));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a lost transport is not waited for"
        );
        assert_eq!(
            builder.core.authz_head_calls(),
            0,
            "an undecided answer never asks for the head"
        );
    }

    /// A snapshot that closes after the pre-check wait is waited for inside the confirm loop and
    /// decided on the publication, not answered from the closed one.
    #[tokio::test]
    async fn a_snapshot_closed_at_the_check_is_waited_for_then_decided() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let installed = edge.tenant_policies().version(builder.tenant).unwrap().0;
        edge.tenant_policies()
            .invalidate(builder.tenant, installed + 1)
            .unwrap();
        let policies = edge.tenant_policies().clone();
        let core = builder.core.clone();
        let (tenant, user) = (builder.tenant, builder.user);
        let publish = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let principal = core.bound_principal(tenant, user).await.unwrap();
            core.set_tenant_policy_document(
                tenant,
                crate::tenant_policies::test_document(
                    tenant,
                    installed + 1,
                    std::collections::BTreeMap::from([(
                        principal.profile_id.unwrap(),
                        ["API_ACCESS".to_owned()].into(),
                    )]),
                ),
            );
            policies.reload(tenant).await.unwrap();
        });
        let (answer, calls) = confirmed(&edge, &builder, |_| None).await;
        publish.await.unwrap();
        assert_eq!((answer, calls), (Ok(()), 2));
        assert_eq!(edge.tenant_policies().version(builder.tenant).unwrap().0, installed + 1);
    }

    /// With the wait disabled, a closed tenant snapshot answers at once, and the answer is the
    /// retryable `503`, not the `403` of a decision; nothing is reported as a denial.
    #[tokio::test]
    async fn a_closed_tenant_snapshot_without_a_wait_is_503_at_once() {
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(settings::TENANT_POLICY_REFRESH_WAIT, json!(0));
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let installed = edge.tenant_policies().version(builder.tenant).unwrap().0;
        edge.tenant_policies()
            .invalidate(builder.tenant, installed + 1)
            .unwrap();
        let answer = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (answer.status.as_u16(), code(&answer).as_str()),
            (503, "SERVICE_UNAVAILABLE")
        );
        assert_eq!(answer.headers.get("retry-after").unwrap(), "1");
        assert_eq!(edge.reporter().buffered(), 0);
        builder.core.set_tenant_policy_document(
            builder.tenant,
            crate::tenant_policies::test_document(
                builder.tenant,
                installed + 1,
                std::collections::BTreeMap::from([(
                    builder
                        .core
                        .bound_principal(builder.tenant, builder.user)
                        .await
                        .unwrap()
                        .profile_id
                        .unwrap(),
                    ["API_ACCESS".to_owned()].into(),
                )]),
            ),
        );
        edge.tenant_policies().reload(builder.tenant).await.unwrap();
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
    }

    /// Gate 42808228438: a tenant created through another replica is routable here at once (core
    /// answers its slug), before its policy snapshot loads. That is a convergence, not a decision:
    /// `503` with `Retry-After: 1`, never a `403` or an allow, and no `access.denied`. Its
    /// lifecycle event loads it, and the same request is then decided.
    #[tokio::test]
    async fn a_new_tenant_before_its_policy_load_is_503_then_decided() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let tenant = builder.core.add_tenant("beta", "ACTIVE");
        let user = builder.core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let issuer = format!("{}/beta", builder.issuer_base());
        let token = builder.token_with(|claims| {
            claims["iss"] = json!(issuer);
            claims["aud"] = json!(format!("{issuer}/api"));
            claims["tenant_id"] = json!(tenant.to_string());
            claims["sub"] = json!(user.to_string());
        });
        let bearer = format!("Bearer {token}");
        let head = testing::head("GET", "/beta/api/users", &[("authorization", &bearer)]);
        let started = tokio::time::Instant::now();
        let answer = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(
            (answer.status.as_u16(), code(&answer).as_str()),
            (503, "SERVICE_UNAVAILABLE")
        );
        assert_eq!(answer.headers.get("retry-after").unwrap(), "1");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "nothing is pending, so nothing waits"
        );
        assert_eq!(edge.reporter().buffered(), 0);
        edge.dispatcher()
            .deliver(kn_nats::testing::config_delivery(
                "tenants",
                None,
                tenant,
                kn_nats::config::ConfigChange::Created,
            ))
            .await
            .unwrap();
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
    }

    /// `reloaded` may follow lost state (a gap, a reconnect, a failed delivery): unlike the event,
    /// it closes every tenant and drops the caches before anything reloads.
    #[tokio::test]
    async fn reloaded_still_closes_every_tenant_before_it_reloads() {
        let builder = EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(settings::TENANT_POLICY_REFRESH_WAIT, json!(20));
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        let principals = builder.core.principal_calls();
        let (observed, release) = builder.core.pause_next_tenant_policy();
        let dispatcher = edge.dispatcher();
        let reload = tokio::spawn(async move { dispatcher.deliver(kn_nats::testing::reloaded_delivery()).await });
        observed.notified().await;
        assert_eq!(reply(edge.decide(&head, Phase::Ready).await).status, 503);
        release.notify_one();
        reload.await.unwrap().unwrap();
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Forward(_)));
        assert!(builder.core.principal_calls() > principals, "the caches were dropped");
    }

    #[tokio::test]
    async fn pipeline_profile_move_rejects_pre_invalidation_rpc_answer_and_failed_refresh() {
        for refresh_fails in [false, true] {
            let builder = EdgeBuilder::new();
            synthetic_route(&builder);
            let edge = builder.build_loaded().await;
            let principal = builder
                .core
                .bound_principal(builder.tenant, builder.user)
                .await
                .unwrap();
            let old_profile = principal.profile_id.unwrap();
            let new_profile = Uuid::now_v7();
            builder.core.set_tenant_policy_document(
                builder.tenant,
                crate::tenant_policies::test_document(
                    builder.tenant,
                    100,
                    std::collections::BTreeMap::from([
                        (
                            old_profile,
                            ["API_ACCESS".to_owned(), "SYNTHETIC_ROUTE".to_owned()].into(),
                        ),
                        (new_profile, ["API_ACCESS".to_owned()].into()),
                    ]),
                ),
            );
            edge.tenant_policies().reload(builder.tenant).await.unwrap();
            edge.principals().drop_user(builder.user);
            let before = builder.core.principal_calls();
            let (observed, release) = builder.core.pause_next_principal();
            let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
            let deciding = edge.clone();
            let request = tokio::spawn(async move { deciding.decide(&head, Phase::Ready).await });
            observed.notified().await;
            builder.core.set_principal_profile(builder.user, Some(new_profile));
            edge.principals().drop_user(builder.user);
            if refresh_fails {
                builder.core.fail_calls(true);
            }
            release.notify_one();
            assert_eq!(
                reply(request.await.unwrap()).status,
                if refresh_fails { 503 } else { 403 }
            );
            assert_eq!(
                builder.core.principal_calls(),
                before + 2,
                "one bounded fresh binding read after the obsolete RPC"
            );
        }
    }

    // Kn-dev spec p9/02 R25, R34: the credential's binding.

    fn inval(subject: &str, tenant: Option<Uuid>) -> kn_nats::Delivery {
        kn_nats::Delivery::Message(kn_nats::Received {
            subject: subject.to_owned(),
            payload: Bytes::new(),
            owner: tenant.map_or(kn_nats::Owner::Platform, |t| {
                kn_nats::Owner::Tenant(TenantId::from_uuid(t).unwrap())
            }),
            message_id: None,
            outbox_seq: None,
            stream_seq: 1,
        })
    }

    fn bearer_head(method: &str, target: &str, token: &str) -> RequestHead {
        testing::head(method, target, &[("authorization", &format!("Bearer {token}"))])
    }

    /// The `401` of a refused credential, with the reason the audit and the metric name.
    async fn refused_401(edge: &Edge, head: &RequestHead) {
        let answer = reply(edge.decide(head, Phase::Ready).await);
        assert_eq!(
            (answer.status.as_u16(), code(&answer).as_str()),
            (401, "UNAUTHORIZED"),
            "{head:?}"
        );
    }

    /// R25: an access token without both `org_node` and `org_assignment` is `401` on every route
    /// the edge verifies (`required`, `optional`, module routes), before any principal read.
    #[tokio::test]
    async fn a_token_without_binding_is_refused() {
        let builder = EdgeBuilder::new();
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let edge = builder.build_loaded().await;
        for claim in ["org_node", "org_assignment"] {
            let token = builder.token_with(|claims| {
                claims.as_object_mut().unwrap().remove(claim);
            });
            for (method, target) in [
                ("GET", "/acme/api/users"),
                ("GET", "/acme/api/tenants"),
                ("GET", "/acme/api/me"),
                ("GET", "/acme/modules/acc-x/plans"),
            ] {
                refused_401(&edge, &bearer_head(method, target, &token)).await;
            }
        }
        assert_eq!(builder.core.principal_calls(), 0, "refused before the principal");
        // Bound, the same token passes, and the assertion carries the binding.
        let forwarded = plan(
            edge.decide(&bearer_head("GET", "/acme/api/users", &builder.token()), Phase::Ready)
                .await,
        );
        let claims = assertion_claims(&forwarded);
        assert_eq!(claims["nid"], builder.tenant.to_string());
        assert_eq!(claims["aid"], builder.core.root_assignment(builder.user).to_string());
    }

    /// R25, R29, R30: an assignment that is not `ACTIVE`, or whose node is effectively suspended,
    /// refuses its tokens once the user's (or the node's) invalidation lands.
    #[tokio::test]
    async fn a_suspended_assignment_is_revoked() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let root = builder.core.root_assignment(builder.user);
        let head = bearer_head("GET", "/acme/api/users", &builder.token());
        plan(edge.decide(&head, Phase::Ready).await);
        builder
            .core
            .change_assignment(root, |a| "SUSPENDED".clone_into(&mut a.status));
        edge.principals().on_inval(&inval(
            &format!("kn.inval.principal.{}", builder.user),
            Some(builder.tenant),
        ));
        refused_401(&edge, &head).await;
        // A node suspended above it: the node event drops the tenant's principals.
        builder.core.change_assignment(root, |a| {
            "ACTIVE".clone_into(&mut a.status);
            a.effectively_suspended = true;
        });
        edge.principals().on_inval(&inval(
            &format!("kn.inval.org-node.{}", Uuid::now_v7()),
            Some(builder.tenant),
        ));
        refused_401(&edge, &head).await;
        builder
            .core
            .change_assignment(root, |a| a.effectively_suspended = false);
        edge.principals().on_inval(&inval(
            &format!("kn.inval.org-node.{}", Uuid::now_v7()),
            Some(builder.tenant),
        ));
        plan(edge.decide(&head, Phase::Ready).await);
    }

    /// R25: a token naming another user's assignment, or one core does not know, is `401`.
    #[tokio::test]
    async fn another_users_assignment_is_revoked() {
        let builder = EdgeBuilder::new();
        let other = builder.core.add_principal(builder.tenant, "ACTIVE", &["API_ACCESS"]);
        let edge = builder.build_loaded().await;
        for assignment in [builder.core.root_assignment(other), Uuid::now_v7()] {
            let token = builder.token_at(Binding {
                node: builder.tenant,
                assignment,
            });
            refused_401(&edge, &bearer_head("GET", "/acme/api/users", &token)).await;
        }
        // The principal was read with the token's assignment, never without one.
        assert!(builder.core.principal_assignments().iter().all(Option::is_some));
    }

    /// R25: a token whose `org_node` is not its assignment's node is `401`, the root included.
    #[tokio::test]
    async fn a_token_on_another_node_is_revoked() {
        let builder = EdgeBuilder::new();
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let at_root = builder.token_at(Binding {
            node: builder.tenant,
            assignment,
        });
        refused_401(&edge, &bearer_head("GET", "/acme/api/me", &at_root)).await;
        let elsewhere = builder.token_at(Binding {
            node: Uuid::now_v7(),
            assignment,
        });
        refused_401(&edge, &bearer_head("GET", "/acme/api/me", &elsewhere)).await;
        let right = builder.token_at(Binding { node, assignment });
        plan(
            edge.decide(&bearer_head("GET", "/acme/api/me", &right), Phase::Ready)
                .await,
        );
    }

    /// R25: the principal cache is keyed by `(tenant, user, assignment)`: each assignment reads
    /// its own principal once; the user's invalidation drops every one, a node event the tenant's.
    #[tokio::test]
    async fn cache_is_keyed_by_assignment() {
        let builder = EdgeBuilder::new();
        let root = builder.core.root_assignment(builder.user);
        let node = Uuid::now_v7();
        let below = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let at_root = bearer_head("GET", "/acme/api/me", &builder.token());
        let at_node = bearer_head(
            "GET",
            "/acme/api/me",
            &builder.token_at(Binding {
                node,
                assignment: below,
            }),
        );
        for _ in 0..3 {
            plan(edge.decide(&at_root, Phase::Ready).await);
            plan(edge.decide(&at_node, Phase::Ready).await);
        }
        assert_eq!(
            builder.core.principal_assignments(),
            [Some(root), Some(below)],
            "one read per assignment"
        );
        assert_eq!(edge.principals().len(), 2);
        edge.principals().on_inval(&inval(
            &format!("kn.inval.principal.{}", builder.user),
            Some(builder.tenant),
        ));
        assert!(edge.principals().is_empty(), "the user's every assignment");
        plan(edge.decide(&at_root, Phase::Ready).await);
        plan(edge.decide(&at_node, Phase::Ready).await);
        assert_eq!(edge.principals().len(), 2);
        // A node event of another tenant drops nothing; the tenant's drops every entry of it.
        edge.principals()
            .on_inval(&inval(&format!("kn.inval.org-node.{node}"), Some(Uuid::now_v7())));
        assert_eq!(edge.principals().len(), 2);
        edge.principals()
            .on_inval(&inval(&format!("kn.inval.org-node.{node}"), Some(builder.tenant)));
        assert!(edge.principals().is_empty());
        // A node event without a tenant drops everything (fail safe).
        plan(edge.decide(&at_root, Phase::Ready).await);
        edge.principals()
            .on_inval(&inval(&format!("kn.inval.org-node.{node}"), None));
        assert!(edge.principals().is_empty());
    }

    /// R34: a credential issued at or before its assignment's cutoff is refused (whole seconds,
    /// equal refused); one issued a second later passes. An access token by `iat`, a PAT by
    /// `createdAt`.
    #[tokio::test]
    async fn a_credential_at_the_cutoff_is_refused() {
        let builder = EdgeBuilder::new();
        let root = builder.core.root_assignment(builder.user);
        let iat = Timestamp::now().as_second() - 10;
        builder.core.change_assignment(root, |a| {
            a.access_cutoff_at = Some(Timestamp::from_second(iat).unwrap());
        });
        let expires = Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let (pat, _, mut doc) = builder.core.add_pat(builder.tenant, builder.user, expires);
        let edge = builder.build_loaded().await;
        let at = |seconds: i64| builder.token_with(|claims| claims["iat"] = json!(seconds));
        refused_401(&edge, &bearer_head("GET", "/acme/api/users", &at(iat))).await;
        refused_401(&edge, &bearer_head("GET", "/acme/api/users", &at(iat - 1))).await;
        plan(
            edge.decide(&bearer_head("GET", "/acme/api/users", &at(iat + 1)), Phase::Ready)
                .await,
        );
        // The PAT was created a minute ago, before the cutoff: revoked.
        let answer = reply(
            edge.decide(&bearer_head("GET", "/acme/api/users", &pat), Phase::Ready)
                .await,
        );
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        assert_eq!(detail(&answer), "Token has been revoked");
        // A PAT created in the cutoff's second is refused too; one created after it passes.
        for (created, admitted) in [(iat, false), (iat + 1, true)] {
            doc.created_at = Timestamp::from_second(created).unwrap();
            let (pat, _, _) = builder.core.add_pat_doc(builder.tenant, doc.clone());
            let decision = edge
                .decide(&bearer_head("GET", "/acme/api/users", &pat), Phase::Ready)
                .await;
            assert_eq!(
                matches!(decision, Decision::Forward(_)),
                admitted,
                "createdAt {created}"
            );
        }
    }

    /// Kn-dev spec p9/10 R20: on a custom host the tenant comes from the registry, never from a
    /// slug: `/api/users` reaches `acme`. A holder that is not routable is `404
    /// TENANT_NOT_FOUND`, and a token of another tenant is `401`.
    #[tokio::test]
    async fn a_custom_host_takes_its_tenant_from_the_registry() {
        let builder = EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let host = ("host", testing::CUSTOM_HOST);
        let forwarded = plan(
            edge.decide(
                &testing::authorized(&builder, "GET", "/api/users", &[host]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(forwarded.tenant, Some(builder.tenant));
        assert_eq!(forwarded.target, b"/acme/api/users");
        assert_eq!(forwarded.set.get(X_FORWARDED_HOST).unwrap(), testing::CUSTOM_HOST);
        assert_eq!(forwarded.set.get(X_FORWARDED_PROTO).unwrap(), "https");

        // Another tenant's token: 401, though its own slug would route.
        let other = builder.core.add_tenant("globex", "ACTIVE");
        let user = builder.core.add_principal(other, "ACTIVE", &["API_ACCESS"]);
        let token = builder.token_with(|claims| {
            claims["iss"] = json!(format!("{}/globex", builder.issuer_base()));
            claims["aud"] = json!(format!("{}/globex/api", builder.issuer_base()));
            claims["tenant_id"] = json!(other.to_string());
            claims["sub"] = json!(user.to_string());
        });
        let bearer = format!("Bearer {token}");
        let refused = reply(
            edge.decide(
                &testing::head("GET", "/api/users", &[host, ("authorization", &bearer)]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

        // A holder that stops being routable: 404 TENANT_NOT_FOUND, never another tenant.
        let suspended = builder.core.add_tenant("initech", "SUSPENDED");
        let shop = builder.core.add_custom_host("shop.example.test", suspended);
        edge.hosts()
            .apply(&kn_nats::testing::config_delivery(
                crate::hosts::CUSTOM_HOSTS,
                None,
                shop.domain_id,
                kn_nats::config::ConfigChange::Created,
            ))
            .await
            .unwrap();
        let refused = reply(
            edge.decide(
                &testing::head("GET", "/api/users", &[("host", "shop.example.test")]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(refused.status, StatusCode::NOT_FOUND);
        assert_eq!(code(&refused), "TENANT_NOT_FOUND");
    }

    /// Kn-dev spec p9/10 C14: a host that is neither the platform's nor a custom host resolves
    /// as before the slice (the slug from the path), and the platform host is unchanged.
    #[tokio::test]
    async fn an_unknown_host_resolves_as_today() {
        let builder = EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        for host in [testing::APP_HOST, "other.example.test"] {
            let decision = edge
                .decide(
                    &testing::authorized(&builder, "GET", "/acme/api/users", &[("host", host)]),
                    Phase::Ready,
                )
                .await;
            let claims = testing::assertion_claims(&decision).unwrap();
            assert!(claims.get("hnid").is_none(), "{host}");
            let forwarded = plan(decision);
            assert_eq!(forwarded.target, b"/acme/api/users", "{host}");
            // `/api/users` without a slug is not a tenant path there.
            let unscoped = edge
                .decide(
                    &testing::authorized(&builder, "GET", "/api/users", &[("host", host)]),
                    Phase::Ready,
                )
                .await;
            assert_eq!(reply(unscoped).status, StatusCode::NOT_FOUND, "{host}");
        }
        // `host.json` is the custom host's only.
        let platform = reply(
            edge.decide(&testing::head("GET", "/ui/shell/host.json", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(platform.status, StatusCode::NOT_FOUND);
    }

    /// Kn-dev spec p9/10 R22: the public listener serves a custom host only while no TLS
    /// listener is configured; with one it answers `421`. On the TLS listener the `Host` must be
    /// the connection's SNI and a host the registry still holds.
    #[tokio::test]
    async fn misdirected_requests_are_421() {
        let builder = EdgeBuilder::new().tls_listener();
        let (edge, row) = testing::custom_host_edge(&builder).await;
        let host = ("host", testing::CUSTOM_HOST);
        let misdirected = reply(
            edge.decide(&testing::head("GET", "/api/users", &[host]), Phase::Ready)
                .await,
        );
        assert_eq!(misdirected.status, StatusCode::MISDIRECTED_REQUEST);
        assert_eq!(code(&misdirected), "MISDIRECTED_REQUEST");
        // The platform host is unaffected.
        assert!(matches!(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/api/users", &[]),
                Phase::Ready
            )
            .await,
            Decision::Forward(_)
        ));

        let mut over_tls = testing::authorized(&builder, "GET", "/api/users", &[host]);
        over_tls.tls_sni = Some(testing::CUSTOM_HOST.to_owned());
        assert!(matches!(
            edge.decide(&over_tls, Phase::Ready).await,
            Decision::Forward(_)
        ));
        // Another Host on that connection.
        let mut crossed = testing::head("GET", "/acme/api/users", &[]);
        crossed.tls_sni = Some(testing::CUSTOM_HOST.to_owned());
        assert_eq!(
            reply(edge.decide(&crossed, Phase::Ready).await).status,
            StatusCode::MISDIRECTED_REQUEST
        );
        // The host leaves the registry while the connection stays open.
        builder.core.remove_custom_host(testing::CUSTOM_HOST);
        edge.hosts()
            .apply(&kn_nats::testing::config_delivery(
                crate::hosts::CUSTOM_HOSTS,
                None,
                row.domain_id,
                kn_nats::config::ConfigChange::Deleted,
            ))
            .await
            .unwrap();
        assert_eq!(
            reply(edge.decide(&over_tls, Phase::Ready).await).status,
            StatusCode::MISDIRECTED_REQUEST
        );
    }

    /// Kn-dev spec p9/10 C19: `GET /ui/shell/host.json` on a custom host names its holder's
    /// slug and is never cached.
    #[tokio::test]
    async fn host_json_names_the_slug() {
        let builder = EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let answer = reply(
            edge.decide(
                &testing::head("GET", "/ui/shell/host.json", &[("host", testing::CUSTOM_HOST)]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.headers.get(CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(answer.headers.get(CONTENT_TYPE).unwrap(), "application/json");
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(body, json!({"slug": "acme"}));
    }

    /// Kn-dev spec p9/10 R21: on a custom host, `https://<host>` is the request's own origin, so
    /// a same-host `Origin` is not cross-origin even when no CORS origin is configured.
    #[tokio::test]
    async fn the_custom_host_is_its_own_origin() {
        let builder = EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let origin = format!("https://{}", testing::CUSTOM_HOST);
        let same = edge
            .decide(
                &testing::authorized(
                    &builder,
                    "GET",
                    "/api/users",
                    &[("host", testing::CUSTOM_HOST), ("origin", &origin)],
                ),
                Phase::Ready,
            )
            .await;
        assert!(matches!(same, Decision::Forward(_)), "{same:?}");
        let other = reply(
            edge.decide(
                &testing::authorized(
                    &builder,
                    "GET",
                    "/api/users",
                    &[
                        ("host", testing::CUSTOM_HOST),
                        ("origin", "https://elsewhere.example.test"),
                    ],
                ),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(other.status, StatusCode::FORBIDDEN);
    }
}
