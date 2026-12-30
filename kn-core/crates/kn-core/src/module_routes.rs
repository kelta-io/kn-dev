//! The module route proxy (kn-dev spec p4/06 C13–C21). **Security path** (CODEOWNERS; kn-dev
//! CLAUDE.md rule 10): module-host code.
//!
//! `/{slug}/modules/{moduleId}{rest}` is core's side of a module route. The edge matched the
//! request against the tenant document's `moduleRoutes`, checked the credential and the route's
//! permission, and forwarded it here like any route. Core checks again, from the database at the
//! moment of the call (the edge's document may lag a disable by its reload, and disable is the
//! kill switch), and makes the signed module call through [`core_modules::call::CallClient`]. In
//! this order, and nothing is called before the last check passes:
//!
//! 1. The `Kn-Assertion` verifies (the gate); a module's principal token (`amr` `service`) is
//!    `403`.
//! 2. A rest holding `%2F` or `%5C` is `400 INVALID_PATH`.
//! 3. The replica's and the tenant's in-flight caps are taken (`503 MODULE_BUSY`), held to the
//!    call's end.
//! 4. One short read transaction: the `active` install of the module and the route matching the
//!    rest and the method, else `404`.
//! 5. A `required` route: the caller is `ACTIVE` and holds `API_ACCESS` and the route's
//!    permission (`403`). A `public` route: the tenant's public cap is taken too.
//! 6. A request `Content-Encoding` other than `identity` is `415`.
//! 7. The body: a declared length over the cap is `413` before a byte is read; the cap's bytes
//!    are reserved from the replica's budget (`503`); the body is read under the route's timeout
//!    (`408`) and up to the cap (`413`).
//! 8. Slice p4/04's call admission ([`core_modules::admission::admit`]): an open breaker is
//!    `503 MODULE_UNAVAILABLE`. The call's outcome then counts for the breaker as p4/04 C29 has
//!    it: no usable answer or a `5xx` is a failure, a `4xx` is the caller's.
//! 9. The call: [`RouteCall`], then [`core_modules::route_answer`] decides what of the module's
//!    answer reaches the caller, and the body streams.
//!
//! An `sse` route's `2xx` and a `ws` route's socket are **streams** ([`streams`]): they end with
//! what admitted them. Core's own errors are JSON:API error documents; none carries the module's
//! address, its body or a header value.

pub(crate) mod caps;
pub(crate) mod headers;
pub(crate) mod metrics;
pub(crate) mod socket;
pub mod streams;

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{FromRef, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::ApiError;
use core_api::records::Gate as _;
use core_authz::RecordGate;
use core_authz::records::{Identity, RecordCaller};
use core_modules::admission::{self, InstallCall};
use core_modules::api::ModulesState;
use core_modules::call::{CallClient, CallError, Delegation, Install, PUBLIC_BASE_URL, RouteCall, Sent};
use core_modules::health::{self, Count};
use core_modules::native::{self as native_calls, NativeClient};
use core_modules::route_answer::{self, Invalid, Refused, Rules};
use core_modules::routes::Served;
use core_modules::token::Source;
use core_settings::api::RequestHead;
use futures::StreamExt as _;
use kn_db::Db;
use kn_egress::{BodyStream, EgressError, StreamLimits, Streamed};
use kn_jose::call::{Caller, RouteClaim};
use kn_routes::{Auth, Kind, Route};
use kn_service::{RequestId, Routes};
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

use self::caps::{Budget, Limiter, Reservation, Slot};
use self::metrics::Metrics;
use self::streams::{API_ACCESS, Admitted, End, Registration, Streams};

/// Core's route: everything below a tenant's `modules` segment.
pub const PATH: &str = "/{slug}/modules/{*rest}";

/// `platform.ui-base-url`: where the shell is served, when it is not `platform.public-base-url`.
const UI_BASE_URL: &str = "platform.ui-base-url";
/// The most bytes of resolved settings a route claim carries: the claims are one request header.
const SETTINGS_CLAIM_MAX_BYTES: usize = 8 * 1024;

/// `modules.routes.*` (C22), each read from the platform's settings per call: a value changes
/// only through `ConfigChanged` (rule 3, the settings follower).
pub mod keys {
    /// The largest request body of any route.
    pub const MAX_BODY_BYTES: &str = "modules.routes.max-body-bytes";
    /// An `http` answer's cap.
    pub const MAX_RESPONSE_BYTES: &str = "modules.routes.max-response-bytes";
    /// A `responseMode: stream` answer's `Content-Length` cap (kn-dev spec p4/16).
    pub const MAX_STREAM_BYTES: &str = "modules.routes.max-stream-bytes";
    /// The media types a module may answer with.
    pub const RESPONSE_MEDIA_TYPES: &str = "modules.routes.response-media-types";
    /// The longest silence of a stream.
    pub const STREAM_IDLE_TIMEOUT_MS: &str = "modules.routes.stream-idle-timeout-ms";
    /// The longest life of a stream.
    pub const STREAM_MAX_SECONDS: &str = "modules.routes.stream-max-seconds";
    /// The largest socket message.
    pub const WS_MAX_MESSAGE_BYTES: &str = "modules.routes.ws-max-message-bytes";
    /// Route calls in flight on this replica.
    pub const MAX_IN_FLIGHT: &str = "modules.routes.max-in-flight";
    /// Route calls in flight of one tenant.
    pub const MAX_IN_FLIGHT_PER_TENANT: &str = "modules.routes.max-in-flight-per-tenant";
    /// `public` route calls in flight of one tenant, within its calls.
    pub const MAX_IN_FLIGHT_PUBLIC_PER_TENANT: &str = "modules.routes.max-in-flight-public-per-tenant";
    /// Open streams on this replica.
    pub const MAX_STREAMS: &str = "modules.routes.max-streams";
    /// Open streams of one tenant.
    pub const MAX_STREAMS_PER_TENANT: &str = "modules.routes.max-streams-per-tenant";
    /// Request body bytes being read and held on this replica.
    pub const MAX_BUFFERED_BYTES: &str = "modules.routes.max-buffered-bytes";
}

/// The default of `modules.routes.response-media-types`, when the setting does not read.
const MEDIA_TYPES: [&str; 11] = [
    "application/json",
    "application/*+json",
    "text/event-stream",
    "text/plain",
    "text/csv",
    "application/pdf",
    "application/octet-stream",
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
];

/// A refusal of the proxy: the error document and, for a `503`, `Retry-After: 1`.
pub(crate) struct Refusal {
    error: ApiError,
    retry: bool,
    /// `WWW-Authenticate`, on a `401` that tells the client to refresh its token, or on a
    /// resource route's `401` that names its metadata (kn-dev spec p8/07 C4).
    challenge: Option<String>,
    /// `MODULE_RESPONSE_INVALID` `TOO_LARGE`: [`Refusal::capped`] adds the cap as `meta.limit`.
    too_large: bool,
}

/// The challenge of a source token too close to its expiry (kn-dev spec p5/14 C10, RFC 6750 §3.1).
const INVALID_TOKEN: &str = "Bearer error=\"invalid_token\"";

impl Refusal {
    fn new(status: StatusCode, code: &str, detail: &str) -> Self {
        Self {
            error: ApiError::new(status, code, detail),
            retry: false,
            challenge: None,
            too_large: false,
        }
    }

    /// Kn-dev spec p5/14 C10: the caller's token expires before the call could end, so no
    /// delegated token is minted. `401` with `invalid_token`, so a client refreshes, not `503`.
    fn source_expiring() -> Self {
        Self {
            challenge: Some(INVALID_TOKEN.to_owned()),
            ..Self::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "The access token expires too soon for this call; refresh it",
            )
        }
    }

    fn meta(mut self, key: &str, value: Value) -> Self {
        let mut meta = Map::new();
        meta.insert(key.to_owned(), value);
        self.error = self.error.with_meta(meta);
        self
    }

    fn retry(mut self) -> Self {
        self.retry = true;
        self
    }

    fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "No module route matches this request",
        )
    }

    fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", "Insufficient permissions")
    }

    fn invalid_path() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PATH",
            "The path cannot be passed to the module",
        )
    }

    pub(crate) fn busy() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "MODULE_BUSY",
            "Too many module route calls are open; try again",
        )
        .retry()
    }

    fn too_large(cap: u64) -> Self {
        ApiError::payload_too_large(cap).into()
    }

    fn timeout() -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "MODULE_TIMEOUT",
            "The module did not answer in time",
        )
    }

    fn unreachable(reason: &str) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "MODULE_UNREACHABLE",
            "The module cannot be called",
        )
        .meta("reason", json!(reason))
    }

    /// Kn-dev spec p4/12 C19: a declared redirect answer core cannot pass on. `meta.route` is the
    /// route's key; nothing of the module's answer is shown.
    pub(crate) fn answer_refused(key: &str) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "MODULE_ANSWER_REFUSED",
            "The module's answer cannot be passed on",
        )
        .meta("route", json!(key))
    }

    pub(crate) fn invalid(reason: Invalid) -> Self {
        let mut refusal = Self::new(
            StatusCode::BAD_GATEWAY,
            "MODULE_RESPONSE_INVALID",
            "The module's answer cannot be passed on",
        )
        .meta("reason", json!(reason.reason()));
        refusal.too_large = reason == Invalid::TooLarge;
        refusal
    }

    /// Kn-dev spec p4/16: a `TOO_LARGE` refusal carries the cap it passed as `meta.limit`
    /// (`modules.routes.max-response-bytes`, or `max-stream-bytes` on a stream route); any other
    /// refusal is unchanged.
    pub(crate) fn capped(self, limit: u64) -> Self {
        if self.too_large {
            let mut capped = self.meta("limit", json!(limit));
            capped.too_large = false;
            capped
        } else {
            self
        }
    }

    fn unavailable(code: &str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            "The module call cannot be signed now; try again",
        )
        .retry()
    }

    pub(crate) fn code(&self) -> String {
        self.error.code().to_owned()
    }

    /// Kn-dev spec p8/07 C4: a `401` on a resource route names the route's protected-resource
    /// metadata, `Bearer resource_metadata="<URL>", error="invalid_token"` (the edge admitted a
    /// token, so one was sent). Any other refusal, and a `401` without a metadata URL, is
    /// unchanged.
    fn on_resource(mut self, metadata: Option<&str>) -> Self {
        if let Some(metadata) = metadata
            && self.error.status() == StatusCode::UNAUTHORIZED
        {
            self.challenge = Some(format!(
                "Bearer resource_metadata=\"{metadata}\", error=\"invalid_token\""
            ));
        }
        self
    }
}

/// The resource URI of a resource route (kn-dev spec p8/07 C2), built from core's own route
/// row; `None` for a route without `oauthResource` or a malformed base.
pub(crate) fn route_resource(public_base: &str, slug: &str, route: &Route) -> Option<String> {
    route
        .oauth_resource
        .then(|| kn_routes::module::route_resource_uri(public_base, slug, route))
        .flatten()
}

/// The RFC 9728 metadata URL of a resource route (kn-dev spec p8/07 C3, C4):
/// `{public base}/.well-known/oauth-protected-resource/{slug}/modules/{moduleId}{route path}`,
/// the resource URI ([`kn_routes::module::route_resource_uri`]) with the well-known segments
/// inserted after its origin. `None` for a route without `oauthResource` or a malformed base.
pub(crate) fn metadata_url(public_base: &str, slug: &str, route: &Route) -> Option<String> {
    let resource = route_resource(public_base, slug, route)?;
    let below = format!("/{slug}{}", route.path);
    let base = resource.strip_suffix(&below)?;
    Some(format!("{base}/.well-known/oauth-protected-resource{below}"))
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            retry: false,
            challenge: None,
            too_large: false,
        }
    }
}

impl From<Refused> for Refusal {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Call => Self::new(
                StatusCode::BAD_GATEWAY,
                "MODULE_CALL_REFUSED",
                "The module refused the platform's call",
            ),
            Refused::Error(status) => {
                Self::new(StatusCode::BAD_GATEWAY, "MODULE_ERROR", "The module failed").meta("status", json!(status))
            }
            Refused::Invalid(reason) => Self::invalid(reason),
        }
    }
}

impl From<CallError> for Refusal {
    /// C17 → Failures. No answer names the module's address.
    fn from(error: CallError) -> Self {
        match error {
            CallError::Signing => Self::unavailable("MODULE_SIGNING_UNAVAILABLE"),
            CallError::Token => Self::unavailable("MODULE_TOKEN_UNAVAILABLE"),
            CallError::Invalid | CallError::Egress(EgressError::Request) => Self::invalid_path(),
            CallError::Egress(EgressError::Timeout) => Self::timeout(),
            CallError::Egress(EgressError::Blocked(_)) => Self::unreachable("BLOCKED"),
            CallError::Egress(EgressError::Unreachable) => Self::unreachable("CONNECT"),
            CallError::Egress(EgressError::Tls) => Self::unreachable("TLS"),
            CallError::Egress(EgressError::Protocol) => Self::unreachable("RESET"),
            CallError::Egress(EgressError::TooLarge) => Self::invalid(Invalid::TooLarge),
        }
    }
}

/// The settings of one call.
#[derive(Clone, Debug)]
pub(crate) struct Limits {
    pub(crate) max_body: u64,
    pub(crate) max_response: u64,
    pub(crate) max_stream: u64,
    pub(crate) media_types: Vec<String>,
    pub(crate) stream_idle: Duration,
    pub(crate) stream_max: Duration,
    pub(crate) ws_max_message: usize,
    pub(crate) in_flight: u64,
    pub(crate) in_flight_per_tenant: u64,
    pub(crate) public_per_tenant: u64,
    pub(crate) streams: u64,
    pub(crate) streams_per_tenant: u64,
    pub(crate) buffered: u64,
}

impl Limits {
    /// C22's values, each within its range.
    pub(crate) fn of(view: &View) -> Self {
        let media_types: Vec<String> = view
            .get(keys::RESPONSE_MEDIA_TYPES)
            .unwrap_or_else(|_| MEDIA_TYPES.map(str::to_owned).to_vec());
        Self {
            max_body: view.u64_or(keys::MAX_BODY_BYTES, 4_194_304).clamp(1024, 4_194_304),
            max_response: view
                .u64_or(keys::MAX_RESPONSE_BYTES, 16_777_216)
                .clamp(1024, 67_108_864),
            max_stream: view
                .u64_or(keys::MAX_STREAM_BYTES, 5_368_709_120)
                .clamp(1_048_576, 5_497_558_138_880),
            media_types,
            stream_idle: Duration::from_millis(
                view.u64_or(keys::STREAM_IDLE_TIMEOUT_MS, 300_000)
                    .clamp(1000, 3_600_000),
            ),
            stream_max: Duration::from_secs(view.u64_or(keys::STREAM_MAX_SECONDS, 3600).clamp(60, 86_400)),
            ws_max_message: usize::try_from(
                view.u64_or(keys::WS_MAX_MESSAGE_BYTES, 1_048_576)
                    .clamp(1024, 16_777_216),
            )
            .unwrap_or(1_048_576),
            in_flight: view.u64_or(keys::MAX_IN_FLIGHT, 512).clamp(1, 65_536),
            in_flight_per_tenant: view.u64_or(keys::MAX_IN_FLIGHT_PER_TENANT, 64).clamp(1, 65_536),
            public_per_tenant: view.u64_or(keys::MAX_IN_FLIGHT_PUBLIC_PER_TENANT, 16).clamp(1, 65_536),
            streams: view.u64_or(keys::MAX_STREAMS, 1024).clamp(1, 65_536),
            streams_per_tenant: view.u64_or(keys::MAX_STREAMS_PER_TENANT, 64).clamp(1, 65_536),
            buffered: view
                .u64_or(keys::MAX_BUFFERED_BYTES, 268_435_456)
                .clamp(4_194_304, 17_179_869_184),
        }
    }
}

struct Inner {
    gate: RecordGate,
    db: Db,
    settings: Settings,
    calls: Option<CallClient>,
    modules: Option<ModulesState>,
    /// Kn-dev spec p5/17 C20: the native call client of a platform module's route calls.
    native: Option<NativeClient>,
    streams: Streams,
    in_flight: Arc<Limiter>,
    public: Arc<Limiter>,
    open: Arc<Limiter>,
    buffered: Arc<Budget>,
    metrics: Metrics,
}

/// The route proxy's state, wired once in `service()`.
#[derive(Clone)]
pub struct ModuleRoutes {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ModuleRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleRoutes").finish_non_exhaustive()
    }
}

impl ModuleRoutes {
    /// The proxy over the record routes' gate, the module call client (`None` in a process that
    /// makes no module call: every route call is then `503`) and the stream registry.
    pub fn new(gate: RecordGate, db: Db, settings: Settings, calls: Option<CallClient>, streams: Streams) -> Self {
        Self {
            inner: Arc::new(Inner {
                gate,
                db,
                settings,
                calls,
                modules: None,
                native: None,
                streams,
                in_flight: Arc::default(),
                public: Arc::default(),
                open: Arc::default(),
                buffered: Arc::default(),
                metrics: Metrics::global(),
            }),
        }
    }

    /// With slice p4/04's call admission and breaker (C13 (8)), over the module host's state.
    /// Call it before the state is shared.
    #[must_use]
    pub fn with_admission(mut self, modules: ModulesState) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.modules = Some(modules);
        }
        self
    }

    /// With the native call client (kn-dev spec p5/17 C20): a distribution platform module's
    /// route calls go to its native address. `None`: they are `not-deployed`. Call it before the
    /// state is shared.
    #[must_use]
    pub fn with_native(mut self, native: Option<NativeClient>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.native = native;
        }
        self
    }

    /// The stream registry.
    pub fn streams(&self) -> &Streams {
        &self.inner.streams
    }

    /// The settings the proxy reads per call.
    pub(crate) fn settings(&self) -> &Settings {
        &self.inner.settings
    }

    /// Route calls in flight on this replica.
    pub fn in_flight(&self) -> u64 {
        self.inner.in_flight.open()
    }

    /// The module call client, for tests to observe its token caches and to empty them.
    #[cfg(test)]
    pub(crate) fn calls(&self) -> Option<&CallClient> {
        self.inner.calls.as_ref()
    }
}

/// Adds the proxy: one handler for every method a module route may declare (`HEAD` arrives on
/// the `GET` entry).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModuleRoutes: FromRef<S>,
{
    routes
        .get(PATH, handle)
        .post(PATH, handle)
        .put(PATH, handle)
        .patch(PATH, handle)
        .delete(PATH, handle)
}

/// The module id and the rest of a request path: `/{slug}/modules/{moduleId}{rest}`, raw.
fn split(path: &str) -> Option<(&str, &str)> {
    let after_slug = path.strip_prefix('/')?.split_once('/')?.1;
    let below = after_slug.strip_prefix("modules/")?;
    let (module_id, rest) = match below.find('/') {
        Some(at) => below.split_at(at),
        None => (below, ""),
    };
    kn_routes::module::is_module_id(module_id).then_some((module_id, rest))
}

/// C13 (2): an encoded `/` or `\` (either case).
fn encoded_separator(rest: &str) -> bool {
    let lower = rest.to_ascii_lowercase();
    lower.contains("%2f") || lower.contains("%5c")
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
}

/// C13 (6): no `Content-Encoding`, or `identity`.
fn unencoded(headers: &HeaderMap) -> bool {
    headers.get_all(header::CONTENT_ENCODING).iter().all(|value| {
        value
            .to_str()
            .is_ok_and(|v| v.split(',').all(|c| matches!(c.trim(), "" | "identity")))
    })
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// The route's `timeoutMs`: the derived route holds it as `readMs` less the edge's margin (C3).
fn timeout_of(route: &Route) -> Duration {
    let ms = route
        .timeouts
        .read_ms
        .map_or(kn_routes::module::DEFAULT_TIMEOUT_MS, |read| {
            read.saturating_sub(kn_routes::module::EDGE_READ_MARGIN_MS)
        });
    Duration::from_millis(ms.clamp(1, kn_routes::module::MAX_TIMEOUT_MS))
}

/// What a call holds until it ends.
pub(crate) struct Held {
    _call: Slot,
    _public: Option<Slot>,
}

/// One admitted route call, after C13 (1)–(8).
pub(crate) struct Admission {
    pub(crate) identity: Arc<Identity>,
    pub(crate) served: Served,
    pub(crate) key: String,
    pub(crate) route: Route,
    pub(crate) rest: String,
    pub(crate) caller: Option<Caller>,
    pub(crate) body: Bytes,
    pub(crate) timeout: Duration,
    pub(crate) limits: Limits,
    pub(crate) held: Held,
    pub(crate) reservation: Reservation,
    pub(crate) public_base: String,
    /// The tenant's shell base: the route claim's `ui` (kn-dev spec p4/12 C33).
    pub(crate) ui_base: String,
    /// The hosts of the route's declared redirect answer (kn-dev spec p4/12 C19).
    pub(crate) redirect_hosts: Option<Vec<String>>,
    /// What slice p4/04's admission read for the install; `None` without it.
    pub(crate) install_call: Option<InstallCall>,
    /// On an acting route, whom the delegated token is for (kn-dev spec p5/01 C10).
    pub(crate) delegation: Option<Delegation>,
    /// Kn-dev spec p5/17 C20: a route of a distribution platform module, no install: the call is
    /// native. `served.install_id` is then the registry version's id.
    pub(crate) platform: bool,
}

impl Admission {
    pub(crate) fn required(&self) -> bool {
        self.route.auth != Auth::Public
    }

    /// What admitted a stream of this call; `None` without the credential's claims (`cexp` with
    /// `cjti`, or on an acting `sse` route `cexp` with `cpid`, kn-dev spec p5/01 C13), which only
    /// the edge's `sse` and `ws` routes sign.
    fn stream(&self, gate: &RecordGate) -> Option<(Admitted, i64)> {
        let credential = gate.credential(&self.identity)?;
        let user = gate.subject(&self.identity)?;
        Some((
            Admitted {
                scope: gate.scope(&self.identity),
                module_id: self.served.module_id.clone(),
                install: self.served.install_id,
                key: self.key.clone(),
                route: self.route.clone(),
                identity: self.identity.clone(),
                user,
                marker: marker_of(&credential),
            },
            credential.expires_at(),
        ))
    }
}

/// The revocation key that ends a stream on `credential` (kn-dev spec p5/01 C13).
pub(crate) fn marker_of(credential: &kn_service::assertion::Credential) -> String {
    match credential {
        kn_service::assertion::Credential::AccessToken { jti, .. } => kn_revocation::jwt_key(jti),
        kn_service::assertion::Credential::Pat { id, .. } => kn_revocation::pat_id_key(&id.to_string()),
    }
}

/// When the access token behind a stream expires, as an instant of this process.
pub(crate) fn expiry(expires_at: i64) -> Instant {
    let left = expires_at
        .saturating_mul(1000)
        .saturating_sub(kn_revocation::now_ms())
        .max(0);
    Instant::now() + Duration::from_millis(u64::try_from(left).unwrap_or(0))
}

/// The tenant's shell base (kn-dev spec p4/12 C33): `platform.ui-base-url`, else
/// `platform.public-base-url`, joined with `/{slug}`, with no trailing slash.
pub(crate) fn ui_base(ui: &str, public: &str, slug: &str) -> String {
    let ui = ui.trim().trim_end_matches('/');
    let base = if ui.is_empty() {
        public.trim().trim_end_matches('/')
    } else {
        ui
    };
    format!("{base}/{slug}")
}

/// The signed `route` claim of a route call: the entry's key, the public URL the caller used, the
/// client address on a public route, the shell base and, when the installed version declares
/// settings, the install's resolved settings (kn-dev spec p4/12 C33), and on an acting route
/// `actsFor: "caller"` (kn-dev spec p5/01 C10).
pub(crate) fn route_claim(
    key: &str,
    public_base: &str,
    target: &str,
    client: Option<String>,
    ui_base: &str,
    settings: Option<serde_json::Map<String, Value>>,
    acts_for: bool,
) -> RouteClaim {
    RouteClaim {
        key: key.to_owned(),
        url: format!("{public_base}{target}"),
        client,
        ui: Some(ui_base.to_owned()),
        settings,
        acts_for: acts_for.then_some(kn_jose::call::ActsFor::Caller),
        deadline: None,
        guest_media_admission: None,
    }
}

/// The `route.deadline` of a call that starts at `now_ms` (Unix epoch milliseconds) with `timeout`.
pub(crate) fn deadline_of(now_ms: i64, timeout: Duration) -> i64 {
    now_ms.saturating_add(i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX))
}

/// The route call of `admission` to its module.
pub(crate) fn call_of<'a>(
    admission: &'a Admission,
    head: &'a RequestHead,
    path: &'a str,
    socket: bool,
    extra: Vec<(header::HeaderName, HeaderValue)>,
    client: Option<String>,
) -> RouteCall<'a> {
    let target = head
        .uri
        .path_and_query()
        .map_or_else(|| head.uri.path(), |target| target.as_str());
    // Kn-dev spec p5/14 C4: the matched route's declared `requestHeaders`.
    let served_route = admission
        .served
        .routes
        .iter()
        .find(|served| served.key == admission.key);
    let listed = served_route.map_or(&[][..], |served| served.request_headers.as_slice());
    // Kn-dev spec p5/01 C22, C25 (4): the acting principal token only on an `http` route call
    // whose route row, read for this call, declares `principal` (review finding 7).
    let principal =
        !socket && admission.route.kind == Kind::Http && served_route.is_some_and(|served| served.principal);
    let delegation = admission.delegation.clone().map(|mut delegation| {
        delegation.principal = principal;
        delegation
    });
    let mut forwarded = headers::forwarded(&head.headers, !admission.required(), listed);
    forwarded.extend(extra);
    RouteCall {
        socket,
        method: head.method.clone(),
        path,
        query: head.uri.query(),
        body: admission.body.clone(),
        content_type: text(&head.headers, header::CONTENT_TYPE),
        idempotency_key: text(&head.headers, header::HeaderName::from_static("idempotency-key")),
        caller: admission.caller.clone(),
        delegation,
        route: RouteClaim {
            // Kn-dev spec p5/14 C18: the call's absolute deadline, the call's start plus the
            // route's timeout, so a module gives up on the platform before core gives up on it.
            deadline: Some(deadline_of(kn_revocation::now_ms(), admission.timeout)),
            guest_media_admission: admission.identity.guest_media_admission(),
            ..route_claim(
                &admission.key,
                &admission.public_base,
                target,
                client,
                &admission.ui_base,
                admission.served.settings.clone(),
                admission.route.acts_for.is_some(),
            )
        },
        headers: forwarded,
        traceparent: None,
    }
}

impl ModuleRoutes {
    /// Kn-dev spec p5/01 C10 (1)–(3) for `user`'s call of the acting `route`: the caller's `amr`
    /// is `oidc` or `pat`, or `app` for a resource token of this route (kn-dev spec p8/07 C6), the
    /// assertion carries the source (C13), the source is not revoked, and a PAT source is live in
    /// `tx` and `user`'s. An `app` caller that is not this route's resource token is
    /// `403 FORBIDDEN`; every other refusal is `401 UNAUTHORIZED`.
    async fn delegation(
        &self,
        identity: &Identity,
        user: Uuid,
        route: &Route,
        tx: &mut kn_db::TenantTx<'_>,
    ) -> Result<Delegation, Refusal> {
        use kn_service::assertion::{Amr, Credential};
        let gate = &self.inner.gate;
        let mut resource = None;
        let source = match (identity.assertion_amr(), gate.credential(identity)) {
            (Some(Amr::Oidc), Some(Credential::AccessToken { jti, expires_at })) => {
                Source::AccessToken { jti, expires_at }
            }
            (Some(Amr::Pat), Some(Credential::Pat { id, expires_at })) => Source::Pat { id, expires_at },
            // Kn-dev spec p8/07 C6: a resource token, only for this route's resource URI and only
            // while the route row, read in `tx` now, carries the flag.
            (Some(Amr::App), credential) => {
                let public_base: String = self.inner.settings.platform().get(PUBLIC_BASE_URL).unwrap_or_default();
                let expected = route_resource(&public_base, &identity.tenant().slug, route);
                match (credential, expected) {
                    (Some(Credential::AccessToken { jti, expires_at }), Some(expected))
                        if identity.assertion_resource() == Some(expected.as_str()) =>
                    {
                        resource = Some(expected);
                        Source::AccessToken { jti, expires_at }
                    }
                    _ => return Err(Refusal::forbidden()),
                }
            }
            _ => return Err(ApiError::unauthorized().into()),
        };
        // A revoked source drops its cached tokens (C10 (4)), a PAT's too: its marker is checked
        // before the table, which refuses a PAT that is not the caller's without dropping
        // anything of its owner's.
        let marker = source.marker();
        if self.inner.streams.is_revoked(&marker) {
            if let Some(calls) = &self.inner.calls {
                calls.tokens().drop_source(&marker);
            }
            return Err(ApiError::unauthorized().into());
        }
        if !source.outlives(jiff::Timestamp::now().as_second(), timeout_of(route)) {
            return Err(Refusal::source_expiring());
        }
        // Kn-dev spec p9/02 R18: the grant request names the source's assignment, a PAT's from
        // its row, an access token's from the assertion's `aid`.
        let mut assignment = identity.assertion_binding().map(|binding| binding.assignment);
        if let Source::Pat { id, .. } = &source {
            let token = core_identity_data::pats::get(tx, user, *id)
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?
                .filter(|token| token.expires_at > jiff::Timestamp::now());
            let Some(token) = token else {
                return Err(ApiError::unauthorized().into());
            };
            assignment = token.org_assignment_id;
        }
        let Some(assignment) = assignment else {
            return Err(ApiError::unauthorized().into());
        };
        Ok(Delegation {
            caller: user,
            source,
            timeout: timeout_of(route),
            resource,
            assignment,
            // Set from the served route row in `call_of`, for this call (kn-dev spec p5/01 C25).
            principal: false,
        })
    }

    /// C13 (5) for `route`: what the edge checked, again (the caller, `API_ACCESS` and the
    /// route's permission), and on an acting route the delegation (kn-dev spec p5/01 C10). The
    /// caller and, on an acting route, whom the delegated token is for.
    async fn check_caller(
        &self,
        identity: &Identity,
        route: &Route,
        tx: &mut kn_db::TenantTx<'_>,
    ) -> Result<(Option<Caller>, Option<Delegation>), Refusal> {
        let gate = &self.inner.gate;
        let required = route.auth != Auth::Public;
        let caller = if required {
            if gate.subject(identity).is_none() {
                return Err(ApiError::unauthorized().into());
            }
            let caller = gate.caller(identity, tx).await?;
            let permission = route.permission.as_deref().unwrap_or(API_ACCESS);
            if !gate.permission_result(&caller, API_ACCESS)? || !gate.permission_result(&caller, permission)? {
                return Err(Refusal::forbidden());
            }
            match caller {
                // Kn-dev spec p8/05 C9, p8/06 R7: a delegated caller's call names the acting install
                // in the signed `caller.via`; the delegated token itself is never forwarded.
                RecordCaller::User(principal) => Some((
                    principal.user_id,
                    Caller {
                        sub: principal.user_id.to_string(),
                        user_type: principal.user_type.clone(),
                        source: None,
                        via: identity.via().map(|install| kn_jose::call::CallerVia {
                            kind: kn_jose::call::VIA_MODULE.to_owned(),
                            user_id: install.to_string(),
                        }),
                        nid: None,
                        aid: None,
                    }
                    // Kn-dev spec p9/06 R43: the request's binding, signed to every module (a
                    // native one forwards it to core's record-access check, R50).
                    .bound(identity.assertion_binding().map(|b| (b.node, b.assignment))),
                )),
                _ => return Err(ApiError::unauthorized().into()),
            }
        } else {
            None
        };
        // Kn-dev spec p5/01 C10 (1)–(3): an acting route needs the caller's credential, and a PAT
        // source live and the caller's, under this transaction.
        let delegation = match (&route.acts_for, &caller) {
            (Some(_), Some((user, _))) => Some(self.delegation(identity, *user, route, tx).await?),
            (Some(_), None) => return Err(ApiError::unauthorized().into()),
            (None, _) => None,
        };
        Ok((caller.map(|(_, caller)| caller), delegation))
    }

    /// C13 (1)–(8): the checks before any call. `Err` carries what the metrics count.
    async fn admit(&self, head: &RequestHead, body: Body) -> Result<Admission, Refusal> {
        let inner = &self.inner;
        let gate = &inner.gate;
        // (1) The assertion, as on every route. A module acting for its caller (kn-dev spec p5/01
        // C12) reaches only the `GET` of a `delegatedCallers` route its install consented to
        // (kn-dev spec p8/05 C9, p8/06 R7), checked in (4) once the route is known; a delegated
        // request that is not a `GET` is refused here, before anything is read. A `service`
        // assertion is refused below, in (4)'s transaction, when its `sub` is an install's
        // principal (kn-dev spec p6/02 C6).
        let identity = gate.identify(head).await?;
        let delegated = identity.is_delegated();
        if delegated && head.method != axum::http::Method::GET {
            return Err(Refusal::forbidden());
        }
        // A delegated request learns nothing of what is installed: a missing module or route is
        // `403`, as a route it may not call.
        let missing = || {
            if delegated {
                Refusal::forbidden()
            } else {
                Refusal::not_found()
            }
        };
        // (2) The rest goes on a request line: an encoded separator would not survive it.
        let (module_id, rest) = split(head.uri.path()).ok_or_else(missing)?;
        if encoded_separator(rest) {
            return Err(Refusal::invalid_path());
        }
        // (3) The caps, from the assertion's tenant, before anything is read.
        let tenant = identity.tenant().clone();
        let platform = inner.settings.platform();
        let limits = Limits::of(&platform);
        let call = inner
            .in_flight
            .take(tenant.id, limits.in_flight, limits.in_flight_per_tenant)
            .ok_or_else(Refusal::busy)?;
        // (4) The install and its served routes, in one short read that ends before the call.
        let method = kn_routes::Method::parse(head.method.as_str()).ok_or_else(Refusal::not_found)?;
        let scope = gate.scope(&identity);
        let mut tx = inner
            .db
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("kn-core:module_routes"))
            .await
            .map_err(|e| ApiError::busy(&e.to_string()))?;
        // (1), continued (kn-dev spec p6/02 C6): a module's own principal never reaches a module
        // route; a connected app's principal (also `service`) is checked like any caller in (5).
        if identity.is_service() && is_install_principal(&mut tx, gate.subject(&identity)).await? {
            return Err(Refusal::forbidden());
        }
        let installed = core_modules::routes::served_of(&mut tx, module_id)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        // Kn-dev spec p5/17 C20: a module no tenant installs may be a distribution platform
        // module, whose routes serve every routable tenant: its version and its platform rows,
        // read now in their own short platform read.
        let (served, platform_module) = match installed {
            Some(served) => (served, false),
            None => (
                platform_served(&inner.db, module_id)
                    .await
                    .map_err(|refusal| match refusal.error.status() {
                        StatusCode::NOT_FOUND if delegated => Refusal::forbidden(),
                        _ => refusal,
                    })?,
                true,
            ),
        };
        let install_call = match &inner.modules {
            Some(modules) if !platform_module => admission::load(modules, &mut tx, module_id)
                .await
                .map_err(|e| ApiError::internal(&e))?,
            _ => None,
        };
        let segments: Vec<&str> = head.uri.path().split('/').skip(2).collect();
        let (key, route, redirect_hosts) = {
            let matched = kn_routes::module::find(served.routes.iter().map(|r| &r.route), &segments, method)
                .ok_or_else(missing)?;
            let entry = served
                .routes
                .iter()
                .find(|r| r.route.id == matched.id)
                .ok_or_else(missing)?;
            (entry.key.clone(), entry.route.clone(), entry.redirect_hosts.clone())
        };
        // P6/15 B3: mixed releases and replay of an ordinary anonymous route proof both
        // fail closed. Only the exact current platform-derived route accepts the debit.
        let media = kn_routes::guest_media_operation(&route).filter(|_| platform_module);
        let expected = kn_jose::guest_media::GuestMediaAdmission::for_key(&key)
            .filter(|_| module_id == kn_jose::guest_media::MODULE);
        if media != expected
            || identity.guest_media_admission() != media
            || media.is_some_and(|operation| {
                gate.subject(&identity).is_some()
                    || !core_api::records::Gate::at_root(gate, &identity)
                    || operation.edge_target(head.method.as_str(), head.uri.path()) != Some(tenant.slug.as_str())
            })
        {
            return Err(missing());
        }
        // Kn-dev spec p9/06 R45: below the root, the matched route's tag decides: kn-protocol's
        // entry for an in-tree module (the tree gate already asked it), else the route's own
        // `tree`, where only `self` passes and a route without one stays refused.
        if !core_api::records::Gate::at_root(gate, &identity)
            && !core_authz::tree_gate::module_route_admits(&head.method, head.uri.path(), route.tree)
        {
            return Err(core_api::ApiError::org_node_not_enforced().into());
        }
        // (4), continued (kn-dev spec p8/05 C9, p8/06 R7): a delegated request reaches only a
        // `delegatedCallers` route that its acting install's stored delegated grants name.
        if delegated {
            consented_route(&mut tx, &identity, &route, module_id, &key).await?;
        }
        // Kn-dev spec p8/07 C4: core's own `401`s on a resource route name its metadata.
        let metadata = {
            let public_base: String = platform.get(PUBLIC_BASE_URL).unwrap_or_default();
            metadata_url(&public_base, &tenant.slug, &route)
        };
        let checked = self
            .check_caller(&identity, &route, &mut tx)
            .await
            .map_err(|refusal| refusal.on_resource(metadata.as_deref()))?;
        let (caller, delegation) = checked;
        let required = route.auth != Auth::Public;
        drop(tx);
        let public = if required {
            None
        } else {
            Some(
                inner
                    .public
                    .take(tenant.id, u64::MAX, limits.public_per_tenant)
                    .ok_or_else(Refusal::busy)?,
            )
        };
        // (6) The body's hash is signed as received: an encoding is never undone here.
        if !unencoded(&head.headers) {
            return Err(Refusal::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "CONTENT_ENCODING_UNSUPPORTED",
                "A module route takes an unencoded request body",
            ));
        }
        // (7) The body: the cap before the read, the bytes reserved, the read under the timeout.
        let timeout = timeout_of(&route);
        let cap = route
            .max_body_bytes
            .unwrap_or(kn_routes::module::DEFAULT_MAX_BODY_BYTES)
            .min(limits.max_body);
        if declared_length(&head.headers).is_some_and(|declared| declared > cap) {
            return Err(Refusal::too_large(cap));
        }
        let reservation = inner.buffered.reserve(cap, limits.buffered).ok_or_else(Refusal::busy)?;
        let read = axum::body::to_bytes(body, usize::try_from(cap).unwrap_or(usize::MAX));
        let body = match tokio::time::timeout(timeout, read).await {
            Err(_) => {
                return Err(Refusal::new(
                    StatusCode::REQUEST_TIMEOUT,
                    "REQUEST_TIMEOUT",
                    "The request body did not arrive in time",
                ));
            }
            Ok(Err(_)) => return Err(Refusal::too_large(cap)),
            Ok(Ok(body)) => body,
        };
        // (8) Slice p4/04's call admission (its C27): the breaker, and the consented base URL.
        if let Some(call) = &install_call {
            admission::admit(call).map_err(|refused| match refused {
                admission::Refusal::NotActive => Refusal::not_found(),
                admission::Refusal::Degraded { .. } => Refusal::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    refused.code(),
                    "The module is not answering; try again later",
                )
                .retry(),
                admission::Refusal::NotConsented => Refusal::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    refused.code(),
                    "The module cannot be called",
                ),
            })?;
        }
        let public_base: String = platform.get(PUBLIC_BASE_URL).unwrap_or_default();
        let public_base = public_base.trim().trim_end_matches('/').to_owned();
        if public_base.is_empty() {
            return Err(Refusal::unavailable("MODULE_SIGNING_UNAVAILABLE"));
        }
        let ui: String = platform.get(UI_BASE_URL).unwrap_or_default();
        let ui_base = ui_base(&ui, &public_base, &tenant.slug);
        // The claims travel in one request header: settings past the bound are never signed.
        if served.settings.as_ref().is_some_and(|settings| {
            serde_json::to_vec(settings).map_or(true, |bytes| bytes.len() > SETTINGS_CLAIM_MAX_BYTES)
        }) {
            return Err(Refusal::unavailable("MODULE_SIGNING_UNAVAILABLE"));
        }
        Ok(Admission {
            identity: Arc::new(identity),
            served,
            key,
            route,
            rest: rest.to_owned(),
            caller,
            delegation,
            body,
            timeout,
            limits,
            held: Held {
                _call: call,
                _public: public,
            },
            reservation,
            public_base,
            ui_base,
            redirect_hosts,
            install_call,
            platform: platform_module,
        })
    }

    /// C13 (9), C14–C19: the call and its answer.
    async fn call(
        &self,
        head: &RequestHead,
        upgrade: Option<WebSocketUpgrade>,
        admission: Admission,
    ) -> Result<Response, Refusal> {
        if admission.platform {
            return self.call_native(head, admission).await;
        }
        let inner = &self.inner;
        let calls = inner
            .calls
            .as_ref()
            .ok_or_else(|| Refusal::unavailable("MODULE_SIGNING_UNAVAILABLE"))?;
        // Kn-dev spec p5/14 C2: an installed native version has no base URL; its route call goes
        // to this process's native address of the module, or is `502 NOT_DEPLOYED`.
        let installed_native = admission.served.base_url.is_none()
            && admission
                .install_call
                .as_ref()
                .is_some_and(|call| core_modules::seed::version_installs_natively(&call.version));
        let native = if installed_native {
            let native = inner
                .native
                .as_ref()
                .and_then(|client| {
                    client
                        .addresses()
                        .get(&admission.served.module_id)
                        .map(|address| (client, address.to_owned()))
                })
                .ok_or_else(|| Refusal::unreachable("NOT_DEPLOYED"))?;
            if admission.route.kind == Kind::Ws {
                return Err(Refusal::not_found());
            }
            Some(native)
        } else {
            None
        };
        let base_url = match &native {
            Some(_) => String::new(),
            None => admission.served.base_url.clone().ok_or_else(Refusal::not_found)?,
        };
        let tenant = admission.identity.tenant().clone();
        let install = Install {
            id: admission.served.install_id,
            principal: admission.served.principal_id,
            tenant_id: tenant.id.as_uuid(),
            tenant_slug: &tenant.slug,
            base_url: &base_url,
        };
        let path = format!("{}{}", kn_jose::call::ROUTES_PATH, admission.rest);
        let started = Instant::now();
        match admission.route.kind {
            Kind::Http => {
                // Kn-dev spec p4/16: a `responseMode: stream` route's answer is a download, passed
                // through unbuffered under the stream bounds once its head is in.
                let download = core_modules::routes::streams_answer(&admission.route);
                let client = (!admission.required())
                    .then(|| inner.gate.client_ip(&admission.identity).map(|ip| ip.to_string()))
                    .flatten();
                let call = call_of(&admission, head, &path, false, Vec::new(), client);
                let limits = download_limits(&admission, download);
                let answer = send_route(
                    calls,
                    native.as_ref(),
                    &install,
                    &admission.served.module_id,
                    call,
                    limits,
                )
                .await;
                self.counted(&admission, count_of(answer.as_ref().map(|(a, _)| a.status)))
                    .await;
                let (answer, sent) = answer.map_err(|e| Refusal::from(e).capped(limits.max_body))?;
                // Kn-dev spec p5/01 review findings 2 and 5: a call that carried the principal
                // token is logged with its caller, route and token `jti`, and its answer is refused
                // when it reflects either token.
                let answer = if sent.carried_principal() {
                    self.principal_answer(&admission, &sent, answer, download, started + admission.timeout)
                        .await?
                } else {
                    answer
                };
                let Admission {
                    route,
                    limits,
                    held,
                    reservation,
                    timeout,
                    redirect_hosts,
                    key,
                    ..
                } = admission;
                drop(reservation);
                // Kn-dev spec p4/12 C19: a declared redirect answer is read and rewritten by core
                // on every `2xx`; any other status passes as on every route.
                if let Some(hosts) = redirect_hosts.filter(|_| answer.status.is_success()) {
                    return redirect_of(answer, &hosts, &key, started + timeout, held).await;
                }
                let required = route.auth != Auth::Public;
                ordinary_or_download(answer, required, &limits, download, started, timeout, held).await
            }
            Kind::Sse => {
                let (admitted, expires_at) = admission
                    .stream(&inner.gate)
                    .ok_or_else(|| Refusal::from(ApiError::unauthorized()))?;
                let slot = inner
                    .open
                    .take(tenant.id, admission.limits.streams, admission.limits.streams_per_tenant)
                    .ok_or_else(Refusal::busy)?;
                let call = call_of(&admission, head, &path, false, Vec::new(), None);
                let limits = StreamLimits {
                    connect: admission.timeout,
                    head: admission.timeout,
                    idle: admission.limits.stream_idle,
                    total: None,
                    max_body: u64::MAX,
                };
                let answer = send_route(
                    calls,
                    native.as_ref(),
                    &install,
                    &admission.served.module_id,
                    call,
                    limits,
                )
                .await;
                self.counted(&admission, count_of(answer.as_ref().map(|(a, _)| a.status)))
                    .await;
                let (answer, _) = answer?;
                let registration = inner.streams.register(admitted).ok_or_else(Refusal::busy)?;
                let Admission {
                    limits, held, timeout, ..
                } = admission;
                let rules = Rules {
                    sse: true,
                    required: true,
                    media_types: &limits.media_types,
                    max_bytes: limits.max_response,
                };
                let open = Open {
                    registration,
                    until: (started + limits.stream_max).min(expiry(expires_at)),
                    _slot: slot,
                    metrics: inner.metrics.clone(),
                };
                // An answer that is not the event stream is an ordinary one: capped here, since
                // the stream's own read has no cap.
                let cap = Some(limits.max_response);
                answer_of(answer, rules, started + timeout, held, Some(open), cap)
                    .await
                    .map_err(|r| r.capped(limits.max_response))
            }
            Kind::Ws => socket::serve(self, head, upgrade, admission, calls, &install, &path).await,
        }
    }

    /// Kn-dev spec p5/17 C20: a distribution platform module's `http` route call, native (spec
    /// p4/07 C15): `{native address}/routes{rest}?{raw query}`, signed for `kn-native://<module>`
    /// with `sub` the module, the tenant's claims, the `route` and `caller` claims, no access
    /// token, and spec p4/06 C14's `required` header allowlist. Not through `kn-egress`. Without
    /// the module's address in this process the call is spec p4/07 C17's `not-deployed`.
    async fn call_native(&self, head: &RequestHead, admission: Admission) -> Result<Response, Refusal> {
        let module_id = admission.served.module_id.clone();
        let native = self
            .inner
            .native
            .as_ref()
            .filter(|native| native.addresses().get(&module_id).is_some())
            .ok_or_else(not_deployed)?;
        if admission.route.kind != Kind::Http {
            return Err(Refusal::not_found());
        }
        let tenant = admission.identity.tenant().clone();
        let path = format!("{}{}", kn_jose::call::ROUTES_PATH, admission.rest);
        let client = admission
            .identity
            .guest_media_admission()
            .and_then(|_| self.inner.gate.client_ip(&admission.identity).map(|ip| ip.to_string()));
        let call = call_of(&admission, head, &path, false, Vec::new(), client);
        let content_type = call.content_type.unwrap_or("application/octet-stream");
        let body = (!call.body.is_empty() || call.content_type.is_some()).then(|| core_modules::call::Body {
            content_type,
            bytes: call.body.clone(),
        });
        let request = native_calls::NativeRequest {
            module_id: &module_id,
            scope: native_calls::Scope::Tenant {
                id: tenant.id.as_uuid(),
                slug: &tenant.slug,
            },
            method: call.method.clone(),
            path: &path,
            query: call.query,
            body,
            idempotency_key: call.idempotency_key,
            caller: call.caller.clone(),
            traceparent: None,
            route: Some(call.route.clone()),
            headers: call.headers.clone(),
        };
        if core_modules::routes::streams_answer(&admission.route) {
            // Kn-dev spec p4/16: a platform module's download (kn-files' content route), streamed.
            let started = Instant::now();
            let limits = download_limits(&admission, true);
            let mut answer = native
                .send_streaming(request, limits)
                .await
                .map_err(|e| Refusal::from(e).capped(limits.max_body))?;
            if admission.identity.guest_media_admission() == Some(kn_jose::guest_media::GuestMediaAdmission::Content)
                && answer.status.is_success()
            {
                if answer.status != StatusCode::OK
                    || !answer
                        .headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok())
                        .is_some_and(|mime| matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp"))
                {
                    return Err(Refusal::invalid(Invalid::ContentType));
                }
                answer.headers.remove(header::CONTENT_DISPOSITION);
            }
            let Admission {
                route,
                limits,
                held,
                reservation,
                timeout,
                ..
            } = admission;
            drop(reservation);
            let required = route.auth != Auth::Public;
            return ordinary_or_download(answer, required, &limits, true, started, timeout, held).await;
        }
        let limits = kn_egress::Limits {
            connect: admission.timeout,
            total: admission.timeout,
            max_body: usize::try_from(admission.limits.max_response).unwrap_or(usize::MAX),
        };
        let answer = match native.send(request, limits).await {
            Err(CallError::Egress(EgressError::TooLarge)) => {
                return Err(Refusal::invalid(Invalid::TooLarge).capped(admission.limits.max_response));
            }
            other => other?,
        };
        let Admission {
            route, limits, held, ..
        } = admission;
        drop(held);
        let rules = Rules {
            sse: false,
            required: route.auth != Auth::Public,
            media_types: &limits.media_types,
            max_bytes: limits.max_response,
        };
        let head = route_answer::head(rules, answer.status, &answer.headers)
            .map_err(|r| Refusal::from(r).capped(limits.max_response))?;
        // Without a media type only an empty body may follow (C16).
        if !head.typed && !answer.body.is_empty() {
            return Err(Refusal::invalid(Invalid::ContentType));
        }
        let mut response = Response::new(Body::from(answer.body));
        *response.status_mut() = head.status;
        *response.headers_mut() = head.headers;
        Ok(response)
    }

    /// Kn-dev spec p5/01 review findings 2 and 5 for a call that carried the acting principal
    /// token: the call's log line and span name the caller, the route and the token's `jti`; an
    /// answer whose headers (`Location` among them) or buffered body hold the bytes of either token
    /// is refused `502 MODULE_ANSWER_REFUSED`, counted and logged on the `security` target. A
    /// `responseMode: stream` download is not buffered: its headers are checked.
    async fn principal_answer(
        &self,
        admission: &Admission,
        sent: &Sent,
        answer: kn_egress::Streamed,
        download: bool,
        deadline: Instant,
    ) -> Result<kn_egress::Streamed, Refusal> {
        let caller = admission.caller.as_ref().map(|caller| caller.sub.clone());
        let jti = sent.principal_jti.as_deref().unwrap_or_default();
        tracing::Span::current().record("principal_jti", jti);
        tracing::info!(
            caller = caller.as_deref().unwrap_or_default(),
            route = %admission.key,
            module = %admission.served.module_id,
            principal_jti = jti,
            "module route call carried the acting principal token"
        );
        let refused = |this: &Self| {
            this.inner.metrics.reflected();
            tracing::warn!(
                target: "security",
                action = "module_answer.token_reflected",
                caller = caller.as_deref().unwrap_or_default(),
                route = %admission.key,
                module = %admission.served.module_id,
                principal_jti = jti,
                "a module answer reflected a token the call carried"
            );
            Refusal::answer_refused(&admission.key)
        };
        if sent.reflected_in_headers(&answer.headers) {
            return Err(refused(self));
        }
        if download && answer.status.is_success() {
            return Ok(answer);
        }
        let kn_egress::Streamed {
            status,
            headers,
            body: mut source,
        } = answer;
        let mut read = Vec::new();
        loop {
            match tokio::time::timeout_at(deadline, next_bytes(&mut source)).await {
                Err(_) => return Err(Refusal::timeout()),
                Ok(None) => break,
                Ok(Some(Err(EgressError::TooLarge))) => return Err(Refusal::invalid(Invalid::TooLarge)),
                Ok(Some(Err(error))) => return Err(CallError::Egress(error).into()),
                Ok(Some(Ok(bytes))) => {
                    read.extend_from_slice(&bytes);
                    if read.len() as u64 > admission.limits.max_response {
                        return Err(Refusal::invalid(Invalid::TooLarge));
                    }
                }
            }
        }
        if sent.reflected_in(&read) {
            return Err(refused(self));
        }
        Ok(kn_egress::Streamed {
            status,
            headers,
            body: kn_egress::BodyStream::buffered(Bytes::from(read)),
        })
    }

    /// Records an admitted call's outcome for the install's breaker (slice p4/04 C28, C29). A
    /// failed write is logged: the call's own outcome stands. A native install has no breaker
    /// (kn-dev spec p5/14 C1), so nothing is recorded.
    pub(crate) async fn counted(&self, admission: &Admission, count: Count) {
        let (Some(modules), Some(call)) = (&self.inner.modules, &admission.install_call) else {
            return;
        };
        if call.is_native() {
            return;
        }
        let scope = self.inner.gate.scope(&admission.identity);
        let recorded = health::Monitor::new(modules.clone())
            .record(&scope, health::Subject::of(&call.install), call.had_failures(), count)
            .await;
        if let Err(error) = recorded {
            tracing::warn!(%error, "a module route call's outcome was not recorded for the breaker");
        }
    }

    /// The request body bytes reserved now (`modules.routes.max-buffered-bytes`), for a test to
    /// wait on: a request that holds its reservation is past every check before its body read.
    #[cfg(test)]
    pub(crate) fn buffered_bytes(&self) -> u64 {
        self.inner.buffered.used()
    }

    pub(crate) fn open_streams(&self) -> &Arc<Limiter> {
        &self.inner.open
    }

    pub(crate) fn gate(&self) -> &RecordGate {
        &self.inner.gate
    }

    pub(crate) fn metrics(&self) -> &Metrics {
        &self.inner.metrics
    }
}

/// An `http` call's stream limits: the route's `timeoutMs` for the head, then for a buffered
/// answer the same deadline for the whole call and `modules.routes.max-response-bytes`, and for a
/// `responseMode: stream` download (kn-dev spec p4/16) the stream's idle timeout, its longest
/// life and `modules.routes.max-stream-bytes`.
fn download_limits(admission: &Admission, download: bool) -> StreamLimits {
    if download {
        StreamLimits {
            connect: admission.timeout,
            head: admission.timeout,
            idle: admission.limits.stream_idle,
            total: Some(admission.limits.stream_max),
            max_body: admission.limits.max_stream,
        }
    } else {
        StreamLimits {
            connect: admission.timeout,
            head: admission.timeout,
            idle: admission.timeout,
            total: Some(admission.timeout),
            max_body: admission.limits.max_response,
        }
    }
}

/// An `http` answer to the caller: on a stream route a `2xx` is a download ([`download_of`]);
/// every other answer is an ordinary one ([`answer_of`]) within `modules.routes.max-response-bytes`
/// and the route's deadline, counted here on a stream route, whose read is bounded by the larger
/// stream cap.
async fn ordinary_or_download(
    answer: Streamed,
    required: bool,
    limits: &Limits,
    download: bool,
    started: Instant,
    timeout: Duration,
    held: Held,
) -> Result<Response, Refusal> {
    if download && answer.status.is_success() {
        let rules = Rules {
            sse: false,
            required,
            media_types: &limits.media_types,
            max_bytes: limits.max_stream,
        };
        return download_of(answer, rules, started + limits.stream_max, held)
            .await
            .map_err(|r| r.capped(limits.max_stream));
    }
    let rules = Rules {
        sse: false,
        required,
        media_types: &limits.media_types,
        max_bytes: limits.max_response,
    };
    let cap = download.then_some(limits.max_response);
    answer_of(answer, rules, started + timeout, held, None, cap)
        .await
        .map_err(|r| r.capped(limits.max_response))
}

/// An `http` or `sse` route call through `kn-egress` to `install`'s base URL, or, for an
/// installed native version (kn-dev spec p5/14 C2), to `native`'s address of `module_id`.
async fn send_route(
    calls: &core_modules::call::CallClient,
    native: Option<&(&NativeClient, String)>,
    install: &Install<'_>,
    module_id: &str,
    call: RouteCall<'_>,
    limits: StreamLimits,
) -> Result<(Streamed, Sent), CallError> {
    let Some((client, address)) = native else {
        return calls.send_route(install, call, limits).await;
    };
    let http = client.http(limits.connect)?;
    let target = core_modules::call::NativeInstall {
        id: install.id,
        principal: install.principal,
        tenant_id: install.tenant_id,
        tenant_slug: install.tenant_slug,
        module_id,
        address,
    };
    calls.send_route_native(&target, &http, call, limits).await
}

/// Kn-dev spec p4/07 C17 for a platform module's route call: no native address here.
fn not_deployed() -> Refusal {
    Refusal::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "MODULE_UNAVAILABLE",
        "The module is not deployed",
    )
    .meta("reason", json!("not-deployed"))
    .retry()
}

/// Kn-dev spec p8/05 C9, p8/06 R7: whether a delegated request may call `route` (`key` of
/// `module_id`): the route declares `delegatedCallers` and the request is its `GET`, and the
/// acting install (the assertion's `act`, the delegation `via`) is an install of this tenant whose
/// stored delegated grants name the route in `moduleRoutes`. Anything else is `403`. The caller's
/// and the install's permissions are decided after, two-sided, in [`ModuleRoutes::check_caller`].
async fn consented_route(
    tx: &mut kn_db::TenantTx<'_>,
    identity: &Identity,
    route: &Route,
    module_id: &str,
    key: &str,
) -> Result<(), Refusal> {
    if !route.delegated_callers || route.acts_for.is_some() {
        return Err(Refusal::forbidden());
    }
    let via = identity.via().ok_or_else(Refusal::forbidden)?;
    let install = core_modules::installs::store::by_principal(tx, via)
        .await
        .map_err(|e| Refusal::from(ApiError::busy(&e.to_string())))?
        .ok_or_else(Refusal::forbidden)?;
    let consented = install
        .delegated_grants
        .as_ref()
        .map(core_modules::installs::grants::of_stored)
        .is_some_and(|grants| grants.allows_module_route(module_id, key));
    if consented { Ok(()) } else { Err(Refusal::forbidden()) }
}

/// Kn-dev spec p6/02 C6: whether a `service` assertion's `sub` is the principal of one of the
/// tenant's installs (a module's own principal), read in the route's transaction. A `service`
/// assertion with no subject is treated as one: it is refused.
async fn is_install_principal(tx: &mut kn_db::TenantTx<'_>, subject: Option<Uuid>) -> Result<bool, Refusal> {
    let Some(subject) = subject else {
        return Ok(true);
    };
    core_modules::installs::store::by_principal(tx, subject)
        .await
        .map(|install| install.is_some())
        .map_err(|e| ApiError::busy(&e.to_string()).into())
}

/// Kn-dev spec p5/17 C20: the routes of `module_id` as a distribution platform module, served
/// to every routable tenant with no install, or `404`.
async fn platform_served(db: &Db, module_id: &str) -> Result<Served, Refusal> {
    let mut ptx = db
        .begin_platform_read(core_modules::store::REGISTRY_READ)
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    let found = core_modules::routes::platform_served(&mut ptx, module_id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    ptx.commit().await.map_err(|e| ApiError::busy(&e.to_string()))?;
    let found = found.ok_or_else(Refusal::not_found)?;
    Ok(Served {
        install_id: found.version_id,
        module_id: found.module_id,
        version: found.version,
        base_url: None,
        principal_id: Uuid::nil(),
        settings: None,
        routes: found.routes,
    })
}

/// How a route call counts for the breaker (slice p4/04 C29), from the module's status or why
/// there is none: a `5xx`, a connection or TLS failure and the deadline are the module's; a `4xx`
/// is its caller's; a blocked destination or a call never sent is neither.
pub(crate) fn count_of(sent: Result<StatusCode, &CallError>) -> Count {
    match sent {
        Ok(status) if status.is_server_error() => Count::Failure(health::MODULE_STATUS),
        Ok(status) if status.is_client_error() => Count::Neutral,
        Ok(_) => Count::Success,
        Err(CallError::Egress(error @ (EgressError::Unreachable | EgressError::Timeout | EgressError::Tls))) => {
            Count::Failure(error.code())
        }
        Err(_) => Count::Neutral,
    }
}

/// An open `sse` stream: its registration, when it must end at the latest, and its slot.
pub(crate) struct Open {
    registration: Registration,
    until: Instant,
    _slot: Slot,
    metrics: Metrics,
}

/// C16: the module's answer as the caller's response, or why it is refused. The body streams
/// through a task that holds the call's caps until it ends. An ordinary answer is cut (the
/// response aborted, never completed) past `deadline` or its cap; an event stream (`open`) ends
/// cleanly with what admitted it.
pub(crate) async fn answer_of(
    answer: Streamed,
    rules: Rules<'_>,
    deadline: Instant,
    held: Held,
    open: Option<Open>,
    cap: Option<u64>,
) -> Result<Response, Refusal> {
    let head = route_answer::head(rules, answer.status, &answer.headers)?;
    let mut source = answer.body;
    let mut first = None;
    // The source ended in the read before the head: it is never polled again (a finished
    // stream may panic when polled), so the answer is empty and needs no pump.
    let mut ended = false;
    if !head.typed {
        // Without a media type only an empty body may follow.
        match tokio::time::timeout_at(deadline, next_bytes(&mut source)).await {
            Err(_) => return Err(Refusal::timeout()),
            Ok(Some(Err(error))) => return Err(CallError::Egress(error).into()),
            Ok(Some(Ok(_))) => return Err(Refusal::invalid(Invalid::ContentType)),
            Ok(None) => ended = true,
        }
    } else if !head.stream {
        // The first chunk before the head goes out, so a module that fails right away is a
        // `502`, not a cut response.
        match tokio::time::timeout_at(deadline, next_bytes(&mut source)).await {
            Err(_) => return Err(Refusal::timeout()),
            Ok(Some(Err(EgressError::TooLarge))) => return Err(Refusal::invalid(Invalid::TooLarge)),
            Ok(Some(Err(error))) => return Err(CallError::Egress(error).into()),
            Ok(Some(Ok(bytes))) => first = Some(bytes),
            Ok(None) => ended = true,
        }
    }
    let stream = head.stream;
    let body = if ended {
        drop((source, held, open));
        Body::empty()
    } else {
        let (sender, mut receiver) = mpsc::channel::<Result<Bytes, std::io::Error>>(8);
        let open = if stream { open } else { None };
        let plan = Plan {
            deadline: (!stream).then_some(deadline),
            cap: if stream { None } else { cap },
            exact: None,
        };
        tokio::spawn(pump(source, first, sender, held, plan, open));
        // A closed receiver answers `None` on every poll, so the body may be polled past its end.
        Body::from_stream(futures::stream::poll_fn(move |cx| receiver.poll_recv(cx)))
    };
    let mut response = Response::new(body);
    *response.status_mut() = head.status;
    *response.headers_mut() = head.headers;
    if stream {
        // An event stream is never buffered on its way out.
        response
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
    }
    Ok(response)
}

/// Kn-dev spec p4/16: a `responseMode: stream` route's `2xx`, a download. Before the status line
/// goes, the answer rules of C16 hold and the module's `Content-Length` must be there
/// (`CONTENT_LENGTH`) and within `rules.max_bytes` (`TOO_LARGE`). Then the bytes pass through as
/// they arrive, never collected, by a task that holds the call's in-flight caps to the end and
/// counts them: more or fewer than the `Content-Length`, an idle gap past
/// `modules.routes.stream-idle-timeout-ms` (the egress read's) or a life past `until`
/// (`modules.routes.stream-max-seconds`) aborts the response, so the caller never gets a short
/// file that looks complete.
pub(crate) async fn download_of(
    answer: Streamed,
    rules: Rules<'_>,
    until: Instant,
    held: Held,
) -> Result<Response, Refusal> {
    let head = route_answer::head(rules, answer.status, &answer.headers)?;
    let length =
        route_answer::declared_length(&answer.headers).ok_or_else(|| Refusal::invalid(Invalid::ContentLength))?;
    if !head.typed && length > 0 {
        // Without a media type only an empty body may follow.
        return Err(Refusal::invalid(Invalid::ContentType));
    }
    let body = if length == 0 {
        drop((answer.body, held));
        Body::empty()
    } else {
        let (sender, mut receiver) = mpsc::channel::<Result<Bytes, std::io::Error>>(8);
        let plan = Plan {
            deadline: Some(until),
            cap: Some(length),
            exact: Some(length),
        };
        tokio::spawn(pump(answer.body, None, sender, held, plan, None));
        Body::from_stream(futures::stream::poll_fn(move |cx| receiver.poll_recv(cx)))
    };
    let mut response = Response::new(body);
    *response.status_mut() = head.status;
    *response.headers_mut() = head.headers;
    // A download is never buffered on its way out.
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

/// Kn-dev spec p4/12 C19: the answer of a route that declares a redirect answer, from the module's
/// `2xx`. Core reads at most [`route_answer::REDIRECT_MAX_BYTES`], checks the document and its URL
/// against the consented `hosts`, and answers `200` with a document it writes itself. Anything
/// else is `502 MODULE_ANSWER_REFUSED` with the route's key; the module's URL is never echoed.
pub(crate) async fn redirect_of(
    answer: Streamed,
    hosts: &[String],
    key: &str,
    deadline: Instant,
    held: Held,
) -> Result<Response, Refusal> {
    let mut source = answer.body;
    let mut body = Vec::new();
    loop {
        match tokio::time::timeout_at(deadline, next_bytes(&mut source)).await {
            Err(_) => return Err(Refusal::timeout()),
            Ok(Some(Err(EgressError::TooLarge))) => return Err(Refusal::answer_refused(key)),
            Ok(Some(Err(error))) => return Err(CallError::Egress(error).into()),
            Ok(Some(Ok(bytes))) => {
                if body.len() + bytes.len() > route_answer::REDIRECT_MAX_BYTES {
                    return Err(Refusal::answer_refused(key));
                }
                body.extend_from_slice(&bytes);
            }
            Ok(None) => break,
        }
    }
    drop(held);
    redirect_response(hosts, key, &body)
}

/// The caller's response for a module's redirect answer `body`, or the refusal.
pub(crate) fn redirect_response(hosts: &[String], key: &str, body: &[u8]) -> Result<Response, Refusal> {
    let document = route_answer::redirect_document(hosts, body).ok_or_else(|| Refusal::answer_refused(key))?;
    let mut response = Response::new(Body::from(document.to_string()));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.api+json"),
    );
    Ok(response)
}

/// The next non-empty chunk.
async fn next_bytes(source: &mut BodyStream) -> Option<Result<Bytes, EgressError>> {
    loop {
        match source.next().await {
            Some(Ok(bytes)) if bytes.is_empty() => {}
            other => return other,
        }
    }
}

fn cut() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "the module's answer was cut")
}

/// An ordinary answer's own bounds, beside the guarded client's.
struct Plan {
    deadline: Option<Instant>,
    cap: Option<u64>,
    /// A download's `Content-Length` (kn-dev spec p4/16): a body that ends short of it is cut.
    exact: Option<u64>,
}

async fn pump(
    mut source: BodyStream,
    first: Option<Bytes>,
    sender: mpsc::Sender<Result<Bytes, std::io::Error>>,
    held: Held,
    plan: Plan,
    mut open: Option<Open>,
) {
    let _held = held;
    let deadline = plan.deadline;
    let mut left = plan
        .cap
        .map(|cap| cap.saturating_sub(first.as_ref().map_or(0, |b| b.len() as u64)));
    if let Some(open) = &open {
        open.metrics.stream(Kind::Sse, 1);
    }
    if let Some(first) = first
        && sender.send(Ok(first)).await.is_err()
    {
        return;
    }
    let far = Instant::now() + Duration::from_secs(86_400 * 365);
    let stop_at = match (&open, deadline) {
        (Some(open), _) => open.until,
        (None, Some(deadline)) => deadline,
        (None, None) => far,
    };
    loop {
        let ended = async {
            match open.as_mut() {
                Some(open) => open.registration.ended().await,
                None => std::future::pending::<End>().await,
            }
        };
        tokio::select! {
            chunk = source.next() => match chunk {
                Some(Ok(bytes)) => {
                    if let Some(left) = left.as_mut() {
                        match left.checked_sub(bytes.len() as u64) {
                            Some(rest) => *left = rest,
                            None => {
                                let _ = sender.send(Err(cut())).await;
                                break;
                            }
                        }
                    }
                    if sender.send(Ok(bytes)).await.is_err() {
                        break;
                    }
                }
                Some(Err(_)) if open.is_none() => {
                    // Past the cap, the deadline or a reset: the response is never completed.
                    let _ = sender.send(Err(cut())).await;
                    break;
                }
                None if plan.exact.is_some() && left != Some(0) => {
                    // A download that ends short of its `Content-Length` is never completed.
                    let _ = sender.send(Err(cut())).await;
                    break;
                }
                // A stream ends by closing the response; the client reconnects.
                Some(Err(_)) | None => break,
            },
            () = tokio::time::sleep_until(stop_at) => {
                if open.is_none() {
                    let _ = sender.send(Err(cut())).await;
                }
                break;
            }
            _ = ended => break,
            () = sender.closed() => break,
        }
    }
    if let Some(open) = &open {
        open.metrics.stream(Kind::Sse, -1);
    }
}

/// Every method of [`PATH`].
#[tracing::instrument(
    name = "module route call",
    skip_all,
    fields(kind = tracing::field::Empty, auth = tracing::field::Empty, status = tracing::field::Empty)
)]
async fn handle(
    State(state): State<ModuleRoutes>,
    request_id: RequestId,
    head: RequestHead,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    body: Body,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, &state.inner.settings);
    let started = std::time::Instant::now();
    let span = tracing::Span::current();
    let mut labels = (Kind::Http, Auth::Required);
    let result = match state.admit(&head, body).await {
        Ok(admission) => {
            labels = (admission.route.kind, admission.route.auth);
            span.record("kind", metrics::kind_label(labels.0));
            span.record("auth", metrics::auth_label(labels.1));
            state.call(&head, upgrade.ok(), admission).await
        }
        Err(refusal) => Err(refusal),
    };
    let (outcome, response) = match result {
        Ok(response) => (metrics::class(response.status().as_u16()).to_owned(), response),
        Err(refusal) => {
            let outcome = refusal.code();
            let mut response = ctx.error(refusal.error);
            if refusal.retry {
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
            }
            if let Some(challenge) = refusal.challenge.and_then(|value| HeaderValue::from_str(&value).ok()) {
                response.headers_mut().insert(header::WWW_AUTHENTICATE, challenge);
            }
            (outcome, response)
        }
    };
    span.record("status", i64::from(response.status().as_u16()));
    state
        .inner
        .metrics
        .call(&outcome, labels.0, labels.1, started.elapsed());
    tracing::debug!(outcome, "module route call");
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn hosts() -> Vec<String> {
        vec!["checkout.example.com".to_owned(), "pay.example.com".to_owned()]
    }

    fn redirect_body(url: &str) -> Vec<u8> {
        json!({"data": {"type": "redirects", "id": "cs_1", "attributes": {"url": url}}})
            .to_string()
            .into_bytes()
    }

    async fn answered(body: &[u8]) -> Result<Value, Refusal> {
        let response = redirect_response(&hosts(), "checkout-sessions", body)?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/vnd.api+json");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        Ok(serde_json::from_slice(&bytes).unwrap())
    }

    /// Kn-dev spec p4/12 C19: a declared redirect answer passes only as a JSON:API document whose
    /// URL is absolute `https`, without userinfo, on the default port, to a declared host, within
    /// 16 KiB. Everything else is `502 MODULE_ANSWER_REFUSED` with the route's key.
    #[tokio::test]
    async fn redirect_answer_checked() {
        let passed = answered(&redirect_body("https://checkout.example.com/c/pay/cs_1#x")).await;
        assert_eq!(
            passed.ok().unwrap(),
            json!({"data": {"type": "redirects", "id": "cs_1",
                "attributes": {"url": "https://checkout.example.com/c/pay/cs_1#x"}}})
        );
        // The explicit default port is the default port; a document without an id passes.
        let no_id = json!({"data": {"type": "redirects", "attributes": {"url": "https://pay.example.com:443/p"}}});
        let passed = answered(no_id.to_string().as_bytes()).await.ok().unwrap();
        assert_eq!(passed["data"]["attributes"]["url"], "https://pay.example.com/p");
        assert!(passed["data"].get("id").is_none());

        let mut large = redirect_body("https://checkout.example.com/");
        large.extend(std::iter::repeat_n(b' ', route_answer::REDIRECT_MAX_BYTES));
        let refused: Vec<(&str, Vec<u8>)> = vec![
            ("another host", redirect_body("https://evil.example.net/c")),
            (
                "a subdomain of a declared host",
                redirect_body("https://x.checkout.example.com/"),
            ),
            (
                "a declared host as a suffix",
                redirect_body("https://checkout.example.com.evil.example.net/"),
            ),
            ("http", redirect_body("http://checkout.example.com/c")),
            (
                "another scheme",
                redirect_body("javascript://checkout.example.com/%0aalert(1)"),
            ),
            ("userinfo", redirect_body("https://user@checkout.example.com/c")),
            ("a password", redirect_body("https://user:pw@checkout.example.com/c")),
            (
                "a host behind userinfo",
                redirect_body("https://checkout.example.com@evil.example.net/"),
            ),
            ("another port", redirect_body("https://checkout.example.com:8443/c")),
            ("a relative URL", redirect_body("/c/pay")),
            ("a scheme-relative URL", redirect_body("//checkout.example.com/c")),
            ("an address literal", redirect_body("https://192.0.2.1/c")),
            (
                "no URL",
                json!({"data": {"type": "redirects", "attributes": {}}})
                    .to_string()
                    .into_bytes(),
            ),
            (
                "a URL that is not a string",
                json!({"data": {"type": "redirects", "attributes": {"url": 1}}})
                    .to_string()
                    .into_bytes(),
            ),
            (
                "no type",
                json!({"data": {"attributes": {"url": "https://checkout.example.com/"}}})
                    .to_string()
                    .into_bytes(),
            ),
            (
                "an id that is not a string",
                json!({"data": {"type": "r", "id": 7, "attributes": {"url": "https://checkout.example.com/"}}})
                    .to_string()
                    .into_bytes(),
            ),
            (
                "an error document",
                json!({"errors": [{"code": "X"}]}).to_string().into_bytes(),
            ),
            ("an array", b"[]".to_vec()),
            ("not JSON", b"<html>https://checkout.example.com/</html>".to_vec()),
            ("an empty body", Vec::new()),
            ("more than 16 KiB", large),
        ];
        for (name, body) in refused {
            let refusal = answered(&body).await.err().unwrap_or_else(|| panic!("{name} passed"));
            assert_eq!(refusal.error.status(), StatusCode::BAD_GATEWAY, "{name}");
            assert_eq!(refusal.code(), "MODULE_ANSWER_REFUSED", "{name}");
            assert_eq!(
                refusal.error.errors()[0]["meta"]["route"],
                "checkout-sessions",
                "{name}"
            );
        }
    }

    /// C19: core answers the URL as it parsed it, so core and the browser read one string.
    #[tokio::test]
    async fn redirect_url_reserialized() {
        for (sent, served) in [
            ("https://CHECKOUT.example.com", "https://checkout.example.com/"),
            (
                "https://checkout.example.com:443/a/../b",
                "https://checkout.example.com/b",
            ),
            (
                "https://checkout.example.com/a b?q=1 2",
                "https://checkout.example.com/a%20b?q=1%202",
            ),
            ("  https://checkout.example.com/c\t", "https://checkout.example.com/c"),
            ("https:\\\\checkout.example.com\\c", "https://checkout.example.com/c"),
        ] {
            let document = answered(&redirect_body(sent))
                .await
                .ok()
                .unwrap_or_else(|| panic!("{sent}"));
            assert_eq!(document["data"]["attributes"]["url"], served, "{sent}");
            // Nothing of the module's document but the type and the id is passed on.
            assert_eq!(document["data"].as_object().unwrap().len(), 3);
        }
        let extra = json!({"data": {"type": "redirects", "id": "1", "attributes": {"url": "https://pay.example.com/", "html": "<b>"},
            "links": {"self": "https://evil.example.net/"}}, "meta": {"x": 1}, "included": []});
        let document = answered(extra.to_string().as_bytes()).await.ok().unwrap();
        assert_eq!(
            document,
            json!({"data": {"type": "redirects", "id": "1", "attributes": {"url": "https://pay.example.com/"}}})
        );
    }

    /// C19: a refused answer never shows the module's URL, in the detail or in `meta`.
    #[tokio::test]
    async fn redirect_url_never_echoed() {
        for url in [
            "https://evil.example.net/secret-path?token=abc",
            "http://checkout.example.com/secret-path",
        ] {
            let refusal = answered(&redirect_body(url)).await.err().unwrap();
            let shown = serde_json::to_string(&refusal.error.errors()).unwrap();
            for part in ["evil.example.net", "secret-path", "token=abc", "checkout.example.com"] {
                assert!(!shown.contains(part), "{shown}");
            }
        }
    }

    /// Kn-dev spec p4/12 C33: `route.ui` is `platform.ui-base-url`, else
    /// `platform.public-base-url`, joined with `/{slug}`, with no trailing slash.
    #[test]
    fn route_claim_carries_the_ui_base() {
        assert_eq!(
            ui_base("https://app.example.com", "https://api.example.com", "acme"),
            "https://app.example.com/acme"
        );
        assert_eq!(
            ui_base(" https://app.example.com/ ", "https://api.example.com", "acme"),
            "https://app.example.com/acme"
        );
        // Unset or blank: the public base.
        assert_eq!(
            ui_base("", "https://api.example.com/", "acme"),
            "https://api.example.com/acme"
        );
        assert_eq!(
            ui_base("  ", "https://api.example.com", "acme"),
            "https://api.example.com/acme"
        );
        let claim = route_claim(
            "checkout-sessions",
            "https://api.example.com",
            "/acme/modules/pay/checkout?x=1",
            None,
            &ui_base("https://app.example.com", "https://api.example.com", "acme"),
            None,
            false,
        );
        assert_eq!(claim.ui.as_deref(), Some("https://app.example.com/acme"));
        assert_eq!(claim.url, "https://api.example.com/acme/modules/pay/checkout?x=1");
        let signed = serde_json::to_value(&claim).unwrap();
        assert_eq!(signed["ui"], "https://app.example.com/acme");
        // A public route's claim carries it too, beside the client address.
        let public = route_claim(
            "hook",
            "https://api.example.com",
            "/acme/modules/pay/hook",
            Some("192.0.2.7".into()),
            "https://api.example.com/acme",
            None,
            false,
        );
        assert_eq!(public.ui.as_deref(), Some("https://api.example.com/acme"));
        assert_eq!(public.client.as_deref(), Some("192.0.2.7"));
    }

    /// Kn-dev spec p5/01 C10: an acting route's claim says `actsFor: "caller"`; any other route's
    /// claim has no `actsFor` member.
    #[test]
    fn route_claim_carries_acts_for() {
        let claim = |acts| {
            route_claim(
                "k",
                "https://api.example.com",
                "/t/modules/m/k",
                None,
                "https://api.example.com/t",
                None,
                acts,
            )
        };
        let signed = serde_json::to_value(claim(true)).unwrap();
        assert_eq!(signed["actsFor"], "caller");
        let signed = serde_json::to_value(claim(false)).unwrap();
        assert!(signed.get("actsFor").is_none());
    }

    /// C33: the claim's `settings` are the install's resolved settings when the installed version
    /// declares any (the tenant's value over the default), and absent when it declares none.
    #[test]
    fn route_claim_carries_resolved_settings() {
        use core_modules::routes::settings_of;
        let claim = |settings| {
            route_claim(
                "k",
                "https://api.example.com",
                "/t/modules/m/k",
                None,
                "https://api.example.com/t",
                settings,
                false,
            )
        };
        let defaults = json!({"successPath": "/m/pay/account", "tolerance": 300});
        // Declared, nothing set: the defaults.
        let signed = serde_json::to_value(claim(settings_of(&defaults, &json!({})))).unwrap();
        assert_eq!(signed["settings"], defaults);
        // The tenant's value is what is signed; a key the version does not define is not.
        let own = json!({"tolerance": 120, "gone": true});
        let signed = serde_json::to_value(claim(settings_of(&defaults, &own))).unwrap();
        assert_eq!(
            signed["settings"],
            json!({"successPath": "/m/pay/account", "tolerance": 120})
        );
        // Not declared: no member, whatever the install row holds.
        for own in [json!({}), json!({"tolerance": 120})] {
            let signed = serde_json::to_value(claim(settings_of(&json!({}), &own))).unwrap();
            assert!(signed.get("settings").is_none(), "{signed}");
        }
    }

    /// Kn-dev spec p5/14 C10: a source that expires before the call could end is `401` with
    /// `WWW-Authenticate: Bearer error="invalid_token"` (a client refreshes), never a retryable
    /// `503`; other refusals carry no challenge.
    #[test]
    fn short_lived_source_is_401_invalid_token() {
        let source = Source::AccessToken {
            jti: "j".into(),
            expires_at: 1_010,
        };
        assert!(!source.outlives(1_000, Duration::from_secs(30)));
        let refusal = Refusal::source_expiring();
        assert_eq!(refusal.error.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(refusal.code(), "UNAUTHORIZED");
        assert!(!refusal.retry);
        assert_eq!(refusal.challenge.as_deref(), Some(r#"Bearer error="invalid_token""#));
        assert_eq!(Refusal::from(CallError::Token).challenge, None);
        assert_eq!(Refusal::from(ApiError::unauthorized()).challenge, None);
    }

    /// Kn-dev spec p8/07 C4: core's own `401` on a resource route (a revoked source, a source too
    /// short-lived to mint) names the route's metadata URL, built with the C2 function; a `403`,
    /// and a `401` on a route without the flag, are unchanged.
    #[test]
    fn core_401_on_a_resource_route_names_metadata() {
        let routes = |flag: bool, path: &str| {
            let mut entry = json!({"key": "mcp", "path": path, "methods": ["POST"], "auth": "required",
                "permission": "API_ACCESS", "kind": "sse", "actsFor": "caller"});
            if flag {
                entry["oauthResource"] = json!(true);
            }
            let bytes = serde_json::to_vec(&json!({"formatVersion": 1, "routes": [entry]})).unwrap();
            kn_routes::module::compile("kn-mcp", &kn_routes::module::check(&bytes).unwrap())
                .pop()
                .unwrap()
        };
        let flagged = routes(true, "/");
        let base = "https://Kelta.example.com:443/";
        let metadata = metadata_url(base, "acme", &flagged);
        assert_eq!(
            metadata.as_deref(),
            Some("https://kelta.example.com/.well-known/oauth-protected-resource/acme/modules/kn-mcp")
        );
        assert_eq!(
            route_resource(base, "acme", &flagged).as_deref(),
            kn_routes::module::resource_uri(base, "acme", "kn-mcp", "/").as_deref()
        );
        assert_eq!(
            metadata_url(base, "acme", &routes(true, "/mcp")).as_deref(),
            Some("https://kelta.example.com/.well-known/oauth-protected-resource/acme/modules/kn-mcp/mcp")
        );
        let expected = r#"Bearer resource_metadata="https://kelta.example.com/.well-known/oauth-protected-resource/acme/modules/kn-mcp", error="invalid_token""#;
        for refusal in [Refusal::source_expiring(), ApiError::unauthorized().into()] {
            let refusal = refusal.on_resource(metadata.as_deref());
            assert_eq!(refusal.error.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(refusal.challenge.as_deref(), Some(expected));
        }
        // A `403` carries no challenge; an unflagged route has no metadata, so its `401` keeps
        // spec p5/14 C10's challenge.
        assert_eq!(Refusal::forbidden().on_resource(metadata.as_deref()).challenge, None);
        let plain = routes(false, "/");
        assert_eq!(metadata_url(base, "acme", &plain), None);
        assert_eq!(route_resource(base, "acme", &plain), None);
        assert_eq!(
            Refusal::source_expiring()
                .on_resource(metadata_url(base, "acme", &plain).as_deref())
                .challenge
                .as_deref(),
            Some(INVALID_TOKEN)
        );
        assert_eq!(metadata_url("not a url", "acme", &flagged), None);
    }

    /// Kn-dev spec p5/14 C18: a route call's `route.deadline` is its start plus the route's
    /// timeout, in Unix epoch milliseconds, signed in the claim; it saturates, never wraps.
    #[test]
    fn assertion_carries_route_deadline() {
        assert_eq!(
            deadline_of(1_700_000_000_000, Duration::from_millis(120_000)),
            1_700_000_120_000
        );
        assert_eq!(deadline_of(i64::MAX - 1, Duration::from_secs(5)), i64::MAX);
        let claim = RouteClaim {
            deadline: Some(deadline_of(1_000, Duration::from_millis(1500))),
            ..route_claim(
                "k",
                "https://api.example.com",
                "/t/modules/m/k",
                None,
                "https://api.example.com/t",
                None,
                true,
            )
        };
        let signed = serde_json::to_value(&claim).unwrap();
        assert_eq!(signed["deadline"], 2_500);
        // A claim built without a call (the tests above) carries none.
        let bare = route_claim(
            "k",
            "https://api.example.com",
            "/t/modules/m/k",
            None,
            "https://api.example.com/t",
            None,
            false,
        );
        assert!(serde_json::to_value(&bare).unwrap().get("deadline").is_none());
    }

    #[test]
    fn the_path_splits_into_the_module_and_the_raw_rest() {
        assert_eq!(split("/t1/modules/acc-x/plans"), Some(("acc-x", "/plans")));
        assert_eq!(split("/t1/modules/acc-x"), Some(("acc-x", "")));
        assert_eq!(split("/t1/modules/acc-x/"), Some(("acc-x", "/")));
        assert_eq!(split("/t1/modules/acc-x/a%20b/c"), Some(("acc-x", "/a%20b/c")));
        for no in ["/t1/modules", "/t1/modules/", "/t1/modules/Acc", "/t1/api/x", "/t1"] {
            assert_eq!(split(no), None, "{no}");
        }
    }

    #[test]
    fn encoded_separators_are_found_in_either_case() {
        for bad in ["/a%2Fb", "/a%2fb", "/a%5Cb", "/a%5cb"] {
            assert!(encoded_separator(bad), "{bad}");
        }
        assert!(!encoded_separator("/a%20b/c%25"));
    }

    #[test]
    fn the_timeout_is_the_route_s_own() {
        let file = kn_routes::module::check(
            br#"{"formatVersion":1,"routes":[{"key":"a","path":"/a","methods":["GET"],"auth":"public","timeoutMs":1500}]}"#,
        )
        .unwrap();
        let routes = kn_routes::module::compile("acc-x", &file);
        assert_eq!(timeout_of(&routes[0]), Duration::from_millis(1500));
    }

    #[test]
    fn call_failures_map_to_the_contract() {
        let code = |error: CallError| {
            let refusal = Refusal::from(error);
            (refusal.error.status().as_u16(), refusal.code(), refusal.retry)
        };
        assert_eq!(
            code(CallError::Signing),
            (503, "MODULE_SIGNING_UNAVAILABLE".into(), true)
        );
        assert_eq!(code(CallError::Token), (503, "MODULE_TOKEN_UNAVAILABLE".into(), true));
        assert_eq!(code(CallError::Invalid), (400, "INVALID_PATH".into(), false));
        assert_eq!(
            code(CallError::Egress(EgressError::Timeout)),
            (504, "MODULE_TIMEOUT".into(), false)
        );
        for (error, reason) in [
            (EgressError::Blocked(kn_egress::Blocked::Address), "BLOCKED"),
            (EgressError::Unreachable, "CONNECT"),
            (EgressError::Tls, "TLS"),
            (EgressError::Protocol, "RESET"),
        ] {
            let refusal = Refusal::from(CallError::Egress(error));
            assert_eq!(refusal.code(), "MODULE_UNREACHABLE");
            assert_eq!(refusal.error.errors()[0]["meta"]["reason"], reason);
        }
        let busy = Refusal::busy();
        assert_eq!(
            (busy.error.status().as_u16(), busy.code(), busy.retry),
            (503, "MODULE_BUSY".into(), true)
        );
    }

    #[test]
    fn metrics_labels_are_outcome_kind_and_auth_only() {
        let labels = metrics::call_labels("2xx", "http", "public");
        let keys: Vec<&str> = labels.iter().map(|kv| kv.key.as_str()).collect();
        assert_eq!(keys, ["outcome", "kind", "auth"]);
    }
}
