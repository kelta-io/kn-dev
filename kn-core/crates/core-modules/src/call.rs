//! Signed module calls (kn-dev spec p4/02 C7–C12). **Security path** (CODEOWNERS; kn-dev
//! CLAUDE.md rule 10): module-host code.
//!
//! Every call to a module carries `Authorization: Bearer <assertion>`: an ES256 JWS of
//! `kn_jose::call::CallClaims`, signed with the `module-call` ring's `current` key immediately
//! before the call is sent, never reused, cached or queued. A call that may use the API also
//! carries `Kn-Access-Token`, the install's principal token ([`crate::token`]), and its hash is
//! signed as `ath`. Nothing else identifies the platform or a user: no internal token, no
//! `Kn-Assertion`, no cookie, no user's token. `Authorization` and `Kn-Access-Token` are marked
//! sensitive and never logged.
//!
//! Kn-dev spec p5/01 C25: an acting route call whose route row declares `principal` also carries
//! the install's acting principal token as `Kn-Principal-Token`, bound by `pth`, beside the
//! delegated `Kn-Access-Token`; both come from one cache entry ([`TokenClient::delegated_pair`]),
//! or the call is not sent. `Kn-Principal-Token` is reserved, sensitive and never logged.
//!
//! Every call goes through `kn-egress` with the platform's `net.egress.*` policy, follows no
//! redirect, and never reaches a loopback or link-local address, even an allowlisted one
//! ([`NeverLocal`] and the literal-address check). The request line is the signed `htu` byte for
//! byte: a path with a `.` or `..` segment or an encoded `/` or `\`, or a URL that serializes
//! differently, is refused before signing (`MODULE_CALL_INVALID`).

use std::net::IpAddr;
use std::sync::Arc;

use bytes::Bytes;
use futures::future::BoxFuture;
use http::Method;
use http::header::{ACCEPT_ENCODING, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use kn_egress::{
    Blocked, Egress, EgressError, Limits, Lookup, Policy, Request, Response, StreamLimits, Streamed, Upgrade,
};
use kn_jose::call::{
    CallClaims, CallSubject, Caller, OutgoingCall, RouteClaim, normalize_base_url, path_escapes, request_url,
};
use kn_settings::{Settings, View};
use url::{Host, Url};
use uuid::Uuid;

use crate::ring::Purpose;
use crate::signing::Rings;
use crate::token::{DelegatedFor, Metrics, Source, TokenClient, TokenError, TokenFor};

/// The acting principal token's header (kn-dev spec p5/01 C25 (3)).
pub const PRINCIPAL_TOKEN: HeaderName = HeaderName::from_static("kn-principal-token");

/// The assertion's lifetime setting (C12, C27): 10–60 s, default 30.
pub const LIFETIME: &str = "modules.assertion.lifetime-seconds";

/// The platform's public origin: the assertion's issuer is `{it}/api/modules` (C8).
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";

/// The principal token's header (C11, C21).
pub const ACCESS_TOKEN: HeaderName = HeaderName::from_static("kn-access-token");

/// The idempotency key's header (slices 04, 05).
pub const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");

/// The W3C trace context header.
pub const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");

/// The egress settings (spec p3/05 C18, C22).
const ALLOWED_PORTS: &str = "net.egress.allowed-ports";
const ALLOWED_HOSTS: &str = "net.egress.allowed-hosts";
const DENIED_CIDRS: &str = "net.egress.denied-cidrs";

const LIFETIME_DEFAULT: u64 = 30;
const LIFETIME_MIN: u64 = 10;
const LIFETIME_MAX: u64 = 60;

/// What a call is for: it decides whether the call carries the principal token (C11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallKind {
    /// A health check.
    Health,
    /// The `installed` notice.
    Installed,
    /// The `enabled` notice.
    Enabled,
    /// The `upgraded` notice.
    Upgraded,
    /// The `disabled` notice.
    Disabled,
    /// The `uninstalled` notice.
    Uninstalled,
    /// An action (slice 04).
    Action,
    /// A schedule run (slice 05).
    ScheduleRun,
    /// An event delivery (slice 05).
    EventDelivery,
    /// A `provides` operation (slices 06, 07).
    Provides,
    /// An `http` or `sse` route call (kn-dev spec p4/06 C14).
    Route,
    /// A `ws` route call's handshake (kn-dev spec p4/06 C19): a socket gets no principal token.
    RouteSocket,
}

impl CallKind {
    /// Every kind.
    pub const ALL: [Self; 12] = [
        Self::Health,
        Self::Installed,
        Self::Enabled,
        Self::Upgraded,
        Self::Disabled,
        Self::Uninstalled,
        Self::Action,
        Self::ScheduleRun,
        Self::EventDelivery,
        Self::Provides,
        Self::Route,
        Self::RouteSocket,
    ];

    /// Whether a call of this kind may use the API, so carries `Kn-Access-Token`: never a health
    /// check, nor the `disabled` and `uninstalled` notices, so an install that gets no work holds
    /// no live token; nor a socket's handshake, which outlives any token (kn-dev spec p4/06 C19).
    pub fn uses_api(self) -> bool {
        !matches!(
            self,
            Self::Health | Self::Disabled | Self::Uninstalled | Self::RouteSocket
        )
    }
}

/// The install a call goes to.
#[derive(Clone, Copy, Debug)]
pub struct Install<'a> {
    /// The install id: the assertion's `sub`.
    pub id: Uuid,
    /// Its service principal.
    pub principal: Uuid,
    /// Its tenant.
    pub tenant_id: Uuid,
    /// That tenant's slug.
    pub tenant_slug: &'a str,
    /// The version's base URL, normalized by slice 01 (C9): the assertion's `aud`.
    pub base_url: &'a str,
}

/// A body and its type. Its `Debug` shows the type and the length, never the bytes: a port
/// call's body carries the caller's data (kn-dev spec p4/07 C6).
#[derive(Clone)]
pub struct Body<'a> {
    /// `Content-Type`.
    pub content_type: &'a str,
    /// The bytes as sent.
    pub bytes: Bytes,
}

impl std::fmt::Debug for Body<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Body")
            .field("content_type", &self.content_type)
            .field("len", &self.bytes.len())
            .finish()
    }
}

/// One call.
#[derive(Clone, Debug)]
pub struct ModuleRequest<'a> {
    /// What the call is for.
    pub kind: CallKind,
    /// The method.
    pub method: Method,
    /// The path below the base URL, starting with `/`, built from fixed segments and manifest keys.
    pub path: &'a str,
    /// The query, without `?`, exactly as it goes on the request line.
    pub query: Option<&'a str>,
    /// The body.
    pub body: Option<Body<'a>>,
    /// `Idempotency-Key`.
    pub idempotency_key: Option<&'a str>,
    /// The user whose action caused the call (information only).
    pub caller: Option<Caller>,
    /// The trace context.
    pub traceparent: Option<&'a str>,
}

/// One route call (kn-dev spec p4/06 C14): the caller's request, as the route proxy passes it on.
#[derive(Clone, Debug)]
pub struct RouteCall<'a> {
    /// `true` for a `ws` route's handshake: no principal token (C19).
    pub socket: bool,
    /// The request's method.
    pub method: Method,
    /// `/routes{rest}`: the path below the base URL.
    pub path: &'a str,
    /// The request's raw query, without `?`.
    pub query: Option<&'a str>,
    /// The request body's bytes as received.
    pub body: Bytes,
    /// The request's `Content-Type`, when it sent one.
    pub content_type: Option<&'a str>,
    /// The caller's `Idempotency-Key`, signed as `idk`.
    pub idempotency_key: Option<&'a str>,
    /// The caller of a `required` route; `None` on a `public` one.
    pub caller: Option<Caller>,
    /// The `route` claim.
    pub route: RouteClaim,
    /// On an acting route (`route.actsFor`, kn-dev spec p5/01 C10): whom the delegated token is
    /// for. The call then carries that token in place of the principal token.
    pub delegation: Option<Delegation>,
    /// The caller's headers the route's rule forwards (the allowlist of a `required` route, all
    /// but the denylist of a `public` one, a socket's handshake headers). A name the call client
    /// sets itself ([`RESERVED`]) is dropped.
    pub headers: Vec<(HeaderName, HeaderValue)>,
    /// The trace context.
    pub traceparent: Option<&'a str>,
}

/// The caller and credential of an acting route call (kn-dev spec p5/01 C10).
#[derive(Clone, Debug)]
pub struct Delegation {
    /// The caller (`sub` of the delegated token).
    pub caller: Uuid,
    /// The caller's credential, as the edge signed it.
    pub source: Source,
    /// The route's `timeoutMs`.
    pub timeout: std::time::Duration,
    /// The resource URI of a resource-token source (kn-dev spec p8/07 C6): the assertion's
    /// `rsrc`, which the grant request carries as `claims.resource`.
    pub resource: Option<String>,
    /// The source's org assignment (kn-dev spec p9/02 R18): a PAT's row, else the assertion's
    /// `aid`.
    pub assignment: Uuid,
    /// Whether the route row read for this call declares `principal` (kn-dev spec p5/01 C22,
    /// C25): the call then also carries the install's acting principal token. Never decided from
    /// a cached token (review finding 7).
    pub principal: bool,
}

/// The headers only the call client sets: a forwarded header of one of these names is dropped.
pub const RESERVED: [&str; 9] = [
    "authorization",
    "kn-access-token",
    "kn-principal-token",
    "content-type",
    "content-length",
    "idempotency-key",
    "traceparent",
    "accept-encoding",
    "host",
];

/// Everything of a call that is signed or sent, whatever its kind.
struct Parts<'a> {
    kind: CallKind,
    method: &'a Method,
    path: &'a str,
    query: Option<&'a str>,
    body: Option<(&'a Bytes, Option<&'a str>)>,
    idempotency_key: Option<&'a str>,
    caller: Option<Caller>,
    route: Option<RouteClaim>,
    delegation: Option<&'a Delegation>,
    headers: &'a [(HeaderName, HeaderValue)],
    traceparent: Option<&'a str>,
}

/// The tokens a call carried, for the route proxy's checks of the answer (kn-dev spec p5/01 review
/// finding 2: a module answer that reflects a token is refused) and the call's log line and span
/// (finding 5). Its `Debug` shows neither token.
#[derive(Clone, Default)]
pub struct Sent {
    tokens: Vec<Arc<kn_config::Secret<String>>>,
    /// The acting principal token's `jti`, when the call carried one.
    pub principal_jti: Option<String>,
}

impl std::fmt::Debug for Sent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sent")
            .field("tokens", &self.tokens.len())
            .field("principal_jti", &self.principal_jti)
            .finish()
    }
}

impl Sent {
    /// Whether the call carried the acting principal token.
    pub fn carried_principal(&self) -> bool {
        self.principal_jti.is_some() || self.tokens.len() > 1
    }

    /// Whether `bytes` hold the bytes of a token this call carried. Only a call that carried the
    /// principal token is checked: its tokens are the two of a `principal` route.
    pub fn reflected_in(&self, bytes: &[u8]) -> bool {
        self.carried_principal()
            && self.tokens.iter().any(|token| {
                let needle = token.expose().as_bytes();
                !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == needle)
            })
    }

    /// Whether a header of `headers` (`Location` among them) holds a token this call carried.
    pub fn reflected_in_headers(&self, headers: &http::HeaderMap) -> bool {
        headers.values().any(|value| self.reflected_in(value.as_bytes()))
    }
}

/// Why a call was not answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// `platform.public-base-url` is blank, or the `module-call` ring is not loaded.
    #[error("module signing is unavailable")]
    Signing,
    /// No principal token (transient).
    #[error("the principal token is unavailable")]
    Token,
    /// The call cannot be signed as it would be sent.
    #[error("the module call is invalid")]
    Invalid,
    /// The guarded client refused or failed.
    #[error("{0}")]
    Egress(EgressError),
}

impl CallError {
    /// The error code slices 04 and 05 record.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Signing => "MODULE_SIGNING_UNAVAILABLE",
            Self::Token => "MODULE_TOKEN_UNAVAILABLE",
            Self::Invalid => "MODULE_CALL_INVALID",
            Self::Egress(error) => error.code(),
        }
    }

    /// Whether a retry may succeed: the token, the destination being unreachable or slow.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Token | Self::Egress(EgressError::Unreachable | EgressError::Timeout)
        )
    }
}

impl From<TokenError> for CallError {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::Signing => Self::Signing,
            TokenError::Unavailable => Self::Token,
        }
    }
}

/// Whether `ip` is loopback or link-local, as itself or as the IPv4 it maps: never reached by a
/// module call, even when `net.egress.allowed-hosts` lists it (C11).
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_link_local() || v4.is_unspecified(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local(IpAddr::V4(v4));
            }
            v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// A lookup that refuses a name with any loopback or link-local address (C11): kn-egress checks
/// the denied ranges only for a host that `net.egress.allowed-hosts` does not list.
#[derive(Debug, Clone)]
pub struct NeverLocal<L>(pub L);

impl<L: Lookup> Lookup for NeverLocal<L> {
    fn lookup(&self, host: String, port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        let inner = self.0.lookup(host, port);
        Box::pin(async move {
            let addresses = inner.await?;
            if addresses.iter().any(|ip| is_local(*ip)) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "a module host resolved to a loopback or link-local address",
                ));
            }
            Ok(addresses)
        })
    }
}

/// The guarded client of module calls: `roots` and the system resolver behind [`NeverLocal`].
pub fn egress(roots: &kn_egress::Roots) -> Result<Egress, rustls::Error> {
    egress_with(roots, kn_egress::SystemLookup)
}

/// The guarded client of module calls with `lookup` as its resolver, always behind
/// [`NeverLocal`]: a process passes the system resolver, a test one that names a local
/// non-loopback address.
pub fn egress_with(roots: &kn_egress::Roots, lookup: impl Lookup) -> Result<Egress, rustls::Error> {
    Ok(Egress::new(roots)?.with_lookup(NeverLocal(lookup)))
}

/// A shared resolver, as the process's wiring holds it.
#[derive(Clone)]
pub struct SharedLookup(pub std::sync::Arc<dyn Lookup>);

impl Lookup for SharedLookup {
    fn lookup(&self, host: String, port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        self.0.lookup(host, port)
    }
}

impl std::fmt::Debug for SharedLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedLookup")
    }
}

/// The egress policy of the platform's `net.egress.*` values; `None` when they do not parse.
fn policy(view: &View) -> Option<Policy> {
    let ports: Vec<u16> = view.get(ALLOWED_PORTS).ok()?;
    let hosts: Vec<String> = view.get(ALLOWED_HOSTS).unwrap_or_default();
    let cidrs: Vec<String> = view.get(DENIED_CIDRS).ok()?;
    Policy::new(&ports, &hosts, &cidrs).ok()
}

/// `{platform.public-base-url}/api/modules`, `None` while the setting is blank: the `iss` of every
/// module call, and what kn-core's record-access check (kn-dev spec p6/04 C6) expects.
pub fn issuer(view: &View) -> Option<String> {
    let base: String = view.get(PUBLIC_BASE_URL).ok()?;
    let base = base.trim().trim_end_matches('/');
    (!base.is_empty()).then(|| format!("{base}/api/modules"))
}

/// `modules.assertion.lifetime-seconds`, within its range.
pub(crate) fn lifetime(view: &View) -> i64 {
    i64::try_from(
        view.u64_or(LIFETIME, LIFETIME_DEFAULT)
            .clamp(LIFETIME_MIN, LIFETIME_MAX),
    )
    .unwrap_or(30)
}

fn sensitive(value: &str) -> Result<HeaderValue, CallError> {
    let mut value = HeaderValue::try_from(value).map_err(|_| CallError::Invalid)?;
    value.set_sensitive(true);
    Ok(value)
}

fn plain(value: &str) -> Result<HeaderValue, CallError> {
    HeaderValue::try_from(value).map_err(|_| CallError::Invalid)
}

/// The client of every module call.
#[derive(Clone)]
pub struct CallClient {
    egress: Arc<Egress>,
    rings: Rings,
    tokens: TokenClient,
    settings: Settings,
}

impl std::fmt::Debug for CallClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallClient").finish_non_exhaustive()
    }
}

impl CallClient {
    /// The client over `egress` ([`egress`] in services), signing with `rings` and taking
    /// principal tokens from `tokens`.
    pub fn new(egress: Arc<Egress>, rings: Rings, tokens: TokenClient, settings: Settings) -> Self {
        Self {
            egress,
            rings,
            tokens,
            settings,
        }
    }

    /// The token client, for its invalidation handlers.
    pub fn tokens(&self) -> &TokenClient {
        &self.tokens
    }

    fn metrics(&self) -> &Metrics {
        self.tokens.metrics()
    }

    /// Signs and sends `request` to `install` within `limits`. A retry is another `send`: a new
    /// assertion with a new `jti`.
    pub async fn send(
        &self,
        install: &Install<'_>,
        request: ModuleRequest<'_>,
        limits: Limits,
    ) -> Result<Response, CallError> {
        let parts = Parts {
            kind: request.kind,
            method: &request.method,
            path: request.path,
            query: request.query,
            body: request.body.as_ref().map(|b| (&b.bytes, Some(b.content_type))),
            idempotency_key: request.idempotency_key,
            caller: request.caller.clone(),
            route: None,
            delegation: None,
            headers: &[],
            traceparent: request.traceparent,
        };
        let (policy, outbound, _) = self.signed(install, parts).await?;
        self.egress
            .send(&policy, outbound, limits)
            .await
            .map_err(CallError::Egress)
    }

    /// Signs and sends an `http` or `sse` route call (kn-dev spec p4/06 C14) and answers once the
    /// module's response head is read: the body streams under `limits`.
    pub async fn send_route(
        &self,
        install: &Install<'_>,
        call: RouteCall<'_>,
        limits: StreamLimits,
    ) -> Result<(Streamed, Sent), CallError> {
        let (policy, outbound, sent) = self.signed(install, route_parts(&call)).await?;
        let answer = self
            .egress
            .send_streaming(&policy, outbound, limits)
            .await
            .map_err(CallError::Egress)?;
        Ok((answer, sent))
    }

    /// Signs and sends a `ws` route's handshake (kn-dev spec p4/06 C19) under the same guard: a
    /// `101` gives the module's raw response headers and the connection, which the route proxy
    /// checks as RFC 6455 §4.1 has a client do; any other answer is an ordinary one.
    pub async fn upgrade_route(
        &self,
        install: &Install<'_>,
        call: RouteCall<'_>,
        limits: StreamLimits,
    ) -> Result<Upgrade, CallError> {
        let (policy, outbound, _) = self.signed(install, route_parts(&call)).await?;
        self.egress
            .upgrade(&policy, outbound, limits)
            .await
            .map_err(CallError::Egress)
    }

    /// The egress policy and the signed request of `parts`: the URL check (C9), then
    /// [`Self::sign`].
    async fn signed(&self, install: &Install<'_>, parts: Parts<'_>) -> Result<(Policy, Request, Sent), CallError> {
        let url = target_of(install, parts.path, parts.query)?;
        let platform = self.settings.platform();
        let policy = policy(&platform).ok_or(CallError::Egress(EgressError::Blocked(Blocked::Address)))?;
        let mut outbound = Request::new(parts.method.clone(), url);
        let (headers, sent) = self.sign(install, &parts).await?;
        for (name, value) in headers {
            outbound = outbound.header(name, value);
        }
        if let Some((bytes, _)) = parts.body {
            outbound = outbound.body(bytes.clone());
        }
        Ok((policy, outbound, sent))
    }

    /// The headers of the signed call of `parts` to `install`: the principal token of a call that
    /// may use the API (or the caller's delegated token on an acting route), the claims and their
    /// signature, then the forwarded and framing headers. `install.base_url` is the audience, an
    /// `https` base or, for an installed native version (kn-dev spec p5/14 C2), `kn-native://<id>`.
    async fn sign(
        &self,
        install: &Install<'_>,
        parts: &Parts<'_>,
    ) -> Result<(Vec<(HeaderName, HeaderValue)>, Sent), CallError> {
        let platform = self.settings.platform();
        let issuer = issuer(&platform).ok_or(CallError::Signing)?;
        let lifetime = lifetime(&platform);
        let ring = self.rings.ring(Purpose::ModuleCall).ok_or(CallError::Signing)?;
        // Kn-dev spec p5/01 C10: an acting route's claim and its delegation go together, never on
        // a socket, so no call carries one without the other.
        let acting = parts.route.as_ref().is_some_and(|route| route.acts_for.is_some());
        if acting != parts.delegation.is_some() || (acting && !parts.kind.uses_api()) {
            return Err(CallError::Invalid);
        }
        // Kn-dev spec p5/01 C25 (4): the principal token only on an `http` route call (never a
        // socket, never another kind) whose route row declares it.
        let principal = parts.delegation.is_some_and(|d| d.principal);
        if principal && parts.kind != CallKind::Route {
            return Err(CallError::Invalid);
        }
        let mut acting_token = None;
        let mut principal_jti = None;
        let token = if parts.kind.uses_api() {
            let who = TokenFor {
                install: install.id,
                principal: install.principal,
                tenant_id: install.tenant_id,
                tenant_slug: install.tenant_slug,
            };
            match parts.delegation {
                // Kn-dev spec p5/01 C25: both tokens of one cache entry, or the call is not sent.
                Some(delegation) if delegation.principal => {
                    let route = parts.route.as_ref().map(|r| r.key.as_str()).unwrap_or_default();
                    let pair = self
                        .tokens
                        .delegated_pair(
                            &DelegatedFor {
                                install: who,
                                caller: delegation.caller,
                                source: &delegation.source,
                                timeout: delegation.timeout,
                                resource: delegation.resource.as_deref(),
                                assignment: delegation.assignment,
                            },
                            route,
                        )
                        .await?;
                    acting_token = Some(pair.principal);
                    principal_jti = pair.principal_jti;
                    Some(pair.delegated)
                }
                // The delegated token, in place of the principal token: one token per call (D4).
                Some(delegation) => Some(
                    self.tokens
                        .delegated(&DelegatedFor {
                            install: who,
                            caller: delegation.caller,
                            source: &delegation.source,
                            timeout: delegation.timeout,
                            resource: delegation.resource.as_deref(),
                            assignment: delegation.assignment,
                        })
                        .await?,
                ),
                None => Some(self.tokens.token(&who).await?),
            }
        } else {
            None
        };
        let claims = claims(
            &issuer,
            install,
            parts,
            token.as_deref().map(|t| t.expose().as_str()),
            acting_token.as_deref().map(|t| t.expose().as_str()),
            jiff::Timestamp::now().as_second(),
            lifetime,
            Uuid::new_v4().to_string(),
        );
        // M14 (kn-dev spec p4/06 C15): a `route` claim exactly on a route path, checked before
        // anything is signed, so no call core sends is refused for it.
        if !claims.route_matches_path() {
            return Err(CallError::Invalid);
        }
        let assertion = claims.sign(ring.current()).map_err(|_| CallError::Signing)?;
        self.metrics().signed(Purpose::ModuleCall);
        let mut headers = Vec::new();
        for (name, value) in parts.headers {
            if !RESERVED.contains(&name.as_str()) {
                headers.push((name.clone(), value.clone()));
            }
        }
        headers.push((AUTHORIZATION, sensitive(&format!("Bearer {assertion}"))?));
        drop(assertion);
        if let Some(token) = &token {
            headers.push((ACCESS_TOKEN, sensitive(token.expose())?));
        }
        if let Some(principal) = &acting_token {
            headers.push((PRINCIPAL_TOKEN, sensitive(principal.expose())?));
        }
        if let Some((_, Some(content_type))) = parts.body {
            headers.push((CONTENT_TYPE, plain(content_type)?));
        }
        if let Some(key) = parts.idempotency_key {
            headers.push((IDEMPOTENCY_KEY, plain(key)?));
        }
        if let Some(traceparent) = parts.traceparent {
            headers.push((TRACEPARENT, plain(traceparent)?));
        }
        if parts.route.is_some() {
            // C14, C16: a module answers a route call unencoded.
            headers.push((ACCEPT_ENCODING, HeaderValue::from_static("identity")));
        }
        let sent = Sent {
            tokens: token.into_iter().chain(acting_token).collect(),
            principal_jti,
        };
        Ok((headers, sent))
    }

    /// Kn-dev spec p5/14 C2: an `http` or `sse` route call of an installed native version, sent to
    /// `{address}/routes{rest}?{query}` on `http` (no `kn-egress`, no redirect), and signed as an
    /// `http` install's route call with `aud` `kn-native://<module id>`, `htu` that base followed by
    /// the path and query as sent, `sub` the install id and `Kn-Access-Token` with `ath`. Answers
    /// once the module's response head is read: the body streams under `limits`.
    pub async fn send_route_native(
        &self,
        install: &NativeInstall<'_>,
        http: &reqwest::Client,
        call: RouteCall<'_>,
        limits: StreamLimits,
    ) -> Result<(Streamed, Sent), CallError> {
        let base = kn_jose::call::native_base(install.module_id).ok_or(CallError::Invalid)?;
        if call.socket
            || !call.path.starts_with('/')
            || path_escapes(call.path)
            || call.query.is_some_and(|q| q.contains('#'))
        {
            return Err(CallError::Invalid);
        }
        let signing = Install {
            id: install.id,
            principal: install.principal,
            tenant_id: install.tenant_id,
            tenant_slug: install.tenant_slug,
            base_url: &base,
        };
        let parts = route_parts(&call);
        let (headers, sent) = self.sign(&signing, &parts).await?;
        let url = request_url(install.address, call.path, call.query);
        let mut builder = http.request(call.method.clone(), &url);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        if let Some((bytes, _)) = parts.body {
            builder = builder.body(bytes.clone());
        }
        let started = tokio::time::Instant::now();
        let head = limits.total.map_or(limits.head, |total| total.min(limits.head));
        let answer = tokio::time::timeout(head, builder.send())
            .await
            .map_err(|_| CallError::Egress(EgressError::Timeout))?
            .map_err(|error| {
                CallError::Egress(if error.is_timeout() {
                    EgressError::Timeout
                } else {
                    EgressError::Unreachable
                })
            })?;
        let answer = kn_egress::streamed_answer(answer, limits, started).map_err(CallError::Egress)?;
        Ok((answer, sent))
    }
}

impl CallClient {
    /// Kn-dev spec p5/16 C4: a call of an installed native version that is not a route call (a
    /// direct action call), sent to `{address}{path}?{query}` on `http` (no `kn-egress`, no
    /// redirect) and signed as [`Self::send_route_native`] signs: `aud` `kn-native://<module id>`,
    /// `sub` the install id, and the principal token as `Kn-Access-Token` with `ath`. The answer is
    /// read whole within `limits`.
    ///
    /// # Errors
    /// [`CallError`], as an `http` call's.
    pub async fn send_native(
        &self,
        install: &NativeInstall<'_>,
        http: &reqwest::Client,
        request: ModuleRequest<'_>,
        limits: Limits,
    ) -> Result<Response, CallError> {
        let base = kn_jose::call::native_base(install.module_id).ok_or(CallError::Invalid)?;
        if !request.path.starts_with('/')
            || path_escapes(request.path)
            || request.query.is_some_and(|q| q.contains('#'))
        {
            return Err(CallError::Invalid);
        }
        let signing = Install {
            id: install.id,
            principal: install.principal,
            tenant_id: install.tenant_id,
            tenant_slug: install.tenant_slug,
            base_url: &base,
        };
        let parts = Parts {
            kind: request.kind,
            method: &request.method,
            path: request.path,
            query: request.query,
            body: request.body.as_ref().map(|b| (&b.bytes, Some(b.content_type))),
            idempotency_key: request.idempotency_key,
            caller: request.caller.clone(),
            route: None,
            delegation: None,
            headers: &[],
            traceparent: request.traceparent,
        };
        let mut headers = http::HeaderMap::new();
        for (name, value) in self.sign(&signing, &parts).await?.0 {
            headers.append(name, value);
        }
        let url = request_url(install.address, request.path, request.query);
        let body = request.body.map(|b| b.bytes);
        crate::native::exchange(http, request.method, &url, headers, body, limits).await
    }
}

/// An install of a native version (kn-dev spec p5/14 C1, C2): what its route call is signed for
/// and where this process reaches the module.
#[derive(Clone, Copy, Debug)]
pub struct NativeInstall<'a> {
    /// The install: the assertion's `sub`.
    pub id: Uuid,
    /// The install's service principal.
    pub principal: Uuid,
    /// The tenant.
    pub tenant_id: Uuid,
    /// Its slug.
    pub tenant_slug: &'a str,
    /// The module id: the audience `kn-native://<id>`.
    pub module_id: &'a str,
    /// The module's native address in this process (`KN_NATIVE_MODULE_URLS`).
    pub address: &'a str,
}

fn route_parts<'a>(call: &'a RouteCall<'_>) -> Parts<'a> {
    Parts {
        kind: if call.socket {
            CallKind::RouteSocket
        } else {
            CallKind::Route
        },
        method: &call.method,
        path: call.path,
        query: call.query,
        body: (!call.body.is_empty() || call.content_type.is_some()).then_some((&call.body, call.content_type)),
        idempotency_key: call.idempotency_key,
        caller: call.caller.clone(),
        route: Some(call.route.clone()),
        delegation: call.delegation.as_ref(),
        headers: &call.headers,
        traceparent: call.traceparent,
    }
}

/// C9: the URL `request` goes to, refused (`MODULE_CALL_INVALID`) unless the base URL is as slice
/// 01 stored it, the path stays below it, and the URL serializes as `htu`, byte for byte; refused
/// (`DESTINATION_BLOCKED`) for a loopback or link-local address literal.
pub fn target(install: &Install<'_>, request: &ModuleRequest<'_>) -> Result<Url, CallError> {
    target_of(install, request.path, request.query)
}

/// [`target`] of a path and a query.
pub fn target_of(install: &Install<'_>, path: &str, query: Option<&str>) -> Result<Url, CallError> {
    if normalize_base_url(install.base_url).as_deref() != Some(install.base_url)
        || !path.starts_with('/')
        || path_escapes(path)
        || query.is_some_and(|q| q.contains('#'))
    {
        return Err(CallError::Invalid);
    }
    let htu = request_url(install.base_url, path, query);
    let url = Url::parse(&htu).map_err(|_| CallError::Invalid)?;
    if url.as_str() != htu {
        return Err(CallError::Invalid);
    }
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => is_local(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => is_local(IpAddr::V6(ip)),
        _ => false,
    };
    if local {
        return Err(CallError::Egress(EgressError::Blocked(Blocked::Address)));
    }
    Ok(url)
}

/// C8, C10: the claims of `request` to `install`, carrying `token`, issued at `iat`.
pub fn bind(
    issuer: &str,
    install: &Install<'_>,
    request: &ModuleRequest<'_>,
    token: Option<&str>,
    iat: i64,
    lifetime_seconds: i64,
    jti: String,
) -> CallClaims {
    let parts = Parts {
        kind: request.kind,
        method: &request.method,
        path: request.path,
        query: request.query,
        body: request.body.as_ref().map(|b| (&b.bytes, Some(b.content_type))),
        idempotency_key: request.idempotency_key,
        caller: request.caller.clone(),
        route: None,
        delegation: None,
        headers: &[],
        traceparent: request.traceparent,
    };
    claims(issuer, install, &parts, token, None, iat, lifetime_seconds, jti)
}

/// [`bind`] of a route call (kn-dev spec p4/06 C14): the same claims plus `route`.
pub fn bind_route(
    issuer: &str,
    install: &Install<'_>,
    call: &RouteCall<'_>,
    token: Option<&str>,
    iat: i64,
    lifetime_seconds: i64,
    jti: String,
) -> CallClaims {
    claims(
        issuer,
        install,
        &route_parts(call),
        token,
        None,
        iat,
        lifetime_seconds,
        jti,
    )
}

/// [`bind_route`] of a `principal` route's call (kn-dev spec p5/01 C25): `principal_token` is
/// bound as `pth`.
#[allow(clippy::too_many_arguments)]
pub fn bind_route_with_principal(
    issuer: &str,
    install: &Install<'_>,
    call: &RouteCall<'_>,
    token: Option<&str>,
    principal_token: Option<&str>,
    iat: i64,
    lifetime_seconds: i64,
    jti: String,
) -> CallClaims {
    claims(
        issuer,
        install,
        &route_parts(call),
        token,
        principal_token,
        iat,
        lifetime_seconds,
        jti,
    )
}

#[allow(clippy::too_many_arguments)]
fn claims(
    issuer: &str,
    install: &Install<'_>,
    parts: &Parts<'_>,
    token: Option<&str>,
    principal_token: Option<&str>,
    iat: i64,
    lifetime_seconds: i64,
    jti: String,
) -> CallClaims {
    let method = parts.method.as_str().to_ascii_uppercase();
    let (body, content_type): (&[u8], Option<&str>) = match parts.body {
        Some((bytes, content_type)) => (bytes, content_type),
        None => (&[], None),
    };
    let outgoing = OutgoingCall {
        method: &method,
        base_url: install.base_url,
        path: parts.path,
        query: parts.query,
        body,
        content_type,
        idempotency_key: parts.idempotency_key,
        access_token: token,
        principal_token,
    };
    let subject = CallSubject {
        issuer,
        install_id: &install.id.to_string(),
        tenant_id: &install.tenant_id.to_string(),
        tenant_slug: install.tenant_slug,
        caller: parts.caller.clone(),
        route: parts.route.clone(),
    };
    CallClaims::bind(subject, &outgoing, iat, lifetime_seconds, jti)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::net::{Ipv4Addr, Ipv6Addr};

    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use serde_json::Value;

    use super::*;

    /// kn-protocol `schemas/modules/module-call-vectors.json`, vendored (2ef7a47).
    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/module-call-vectors.json")).unwrap()
    }

    const BASE: &str = "https://modules.example.com/example/api";

    fn install(base_url: &str) -> Install<'_> {
        Install {
            id: Uuid::nil(),
            principal: Uuid::nil(),
            tenant_id: Uuid::nil(),
            tenant_slug: "t1",
            base_url,
        }
    }

    fn get<'a>(path: &'a str, query: Option<&'a str>) -> ModuleRequest<'a> {
        ModuleRequest {
            kind: CallKind::Action,
            method: Method::GET,
            path,
            query,
            body: None,
            idempotency_key: None,
            caller: None,
            traceparent: None,
        }
    }

    fn claims_of(assertion: &str) -> Value {
        let payload = assertion.split('.').nth(1).unwrap();
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
    }

    /// Every vector a module must accept: core binds the same request to the same claims. A
    /// native vector (its own `audience`) is [`crate::native`]'s, and a route call's (a `route`
    /// claim) is the module routes'.
    #[test]
    fn vectors() {
        let all = fixture();
        let issuer = all["issuer"].as_str().unwrap();
        let audience = all["audience"].as_str().unwrap();
        let mut checked = 0;
        for vector in all["vectors"].as_array().unwrap() {
            if vector["expect"]["ok"] != Value::Bool(true) {
                continue;
            }
            let request = &vector["request"];
            let headers = &request["headers"];
            let header = |name: &str| headers.get(name).and_then(Value::as_str);
            let assertion = header("authorization").unwrap().strip_prefix("Bearer ").unwrap();
            let expected = claims_of(assertion);
            if vector.get("audience").is_some() || expected.get("route").is_some() {
                continue;
            }
            let url = request["url"].as_str().unwrap();
            let rest = url.strip_prefix(audience).unwrap();
            let (path, query) = match rest.split_once('?') {
                Some((path, query)) => (path, Some(query)),
                None => (rest, None),
            };
            let bytes = request
                .get("body")
                .and_then(Value::as_str)
                .map(|b| STANDARD.decode(b).unwrap())
                .unwrap_or_default();
            let caller = expected
                .get("caller")
                .map(|c| serde_json::from_value(c.clone()).unwrap());
            let to = Install {
                id: Uuid::parse_str(expected["sub"].as_str().unwrap()).unwrap(),
                principal: Uuid::nil(),
                tenant_id: Uuid::parse_str(expected["tenant_id"].as_str().unwrap()).unwrap(),
                tenant_slug: expected["tenant_slug"].as_str().unwrap(),
                base_url: audience,
            };
            let call = ModuleRequest {
                kind: CallKind::Action,
                method: Method::from_bytes(request["method"].as_str().unwrap().as_bytes()).unwrap(),
                path,
                query,
                body: header("content-type").map(|content_type| Body {
                    content_type,
                    bytes: Bytes::from(bytes.clone()),
                }),
                idempotency_key: header("idempotency-key"),
                caller,
                traceparent: None,
            };
            assert_eq!(target(&to, &call).unwrap().as_str(), url, "{}", vector["name"]);
            let iat = expected["iat"].as_i64().unwrap();
            let bound = bind(
                issuer,
                &to,
                &call,
                header("kn-access-token"),
                iat,
                expected["exp"].as_i64().unwrap() - iat,
                expected["jti"].as_str().unwrap().to_owned(),
            );
            let mut bound = serde_json::to_value(bound).unwrap();
            let mut expected = expected;
            // Member order is the encoder's; the values are the contract.
            bound.as_object_mut().unwrap().sort_keys();
            expected.as_object_mut().unwrap().sort_keys();
            assert_eq!(bound, expected, "{}", vector["name"]);
            checked += 1;
        }
        assert!(checked >= 2, "{checked}");
    }

    #[test]
    fn htu_is_the_request_line_byte_for_byte() {
        let base = install(BASE);
        let call = get("/actions/send", Some("b=2&a=1&c=%20x"));
        let url = target(&base, &call).unwrap();
        let htu = format!("{BASE}/actions/send?b=2&a=1&c=%20x");
        assert_eq!(url.as_str(), htu);
        let claims = bind(
            "https://p.example.com/api/modules",
            &base,
            &call,
            None,
            0,
            30,
            String::new(),
        );
        assert_eq!(claims.htu, htu);
        assert_eq!(claims.aud, BASE);
        assert_eq!(claims.htm, "GET");
    }

    #[test]
    fn query_order_and_encoding_are_kept() {
        let base = install(BASE);
        for query in ["z=1&a=2&a=1", "a=%2B&b=+", "q=%E2%82%AC", "flag"] {
            let url = target(&base, &get("/x", Some(query))).unwrap();
            assert_eq!(url.query(), Some(query));
        }
        // A query the URL serializer would change cannot be sent as signed.
        for query in ["a=b c", "a=\"b\"", "a=1#f"] {
            assert_eq!(
                target(&base, &get("/x", Some(query))).unwrap_err(),
                CallError::Invalid,
                "{query}"
            );
        }
        // Neither can a path it would change.
        assert_eq!(target(&base, &get("/a b", None)).unwrap_err(), CallError::Invalid);
    }

    #[test]
    fn normalization_vectors() {
        let all = fixture();
        for case in all["normalization"].as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            let sent = target(&install(input), &get("/x", None));
            let normalized = case["normalized"].as_str();
            assert_eq!(sent.is_ok(), normalized == Some(input), "{input}");
        }
    }

    #[test]
    fn dot_segments_and_encoded_slashes_are_refused() {
        let all = fixture();
        let base = install(BASE);
        for case in all["pathEscapes"].as_array().unwrap() {
            let path = case["path"].as_str().unwrap();
            let result = target(&base, &get(path, None));
            if case["escapes"] == Value::Bool(true) {
                assert_eq!(result.unwrap_err(), CallError::Invalid, "{path}");
            } else {
                assert!(result.is_ok(), "{path}");
            }
        }
        assert_eq!(target(&base, &get("no-slash", None)).unwrap_err(), CallError::Invalid);
    }

    #[test]
    fn a_loopback_or_link_local_literal_is_blocked() {
        for base in ["https://127.0.0.1", "https://[::1]:8443", "https://169.254.169.254/api"] {
            assert_eq!(
                target(&install(base), &get("/x", None)).unwrap_err(),
                CallError::Egress(EgressError::Blocked(Blocked::Address)),
                "{base}"
            );
        }
    }

    #[test]
    fn caller_only_when_set() {
        let base = install(BASE);
        let mut call = get("/x", None);
        let without = serde_json::to_value(bind("i", &base, &call, None, 0, 30, String::new())).unwrap();
        assert!(without.get("caller").is_none());
        call.caller = Some(Caller {
            sub: Uuid::nil().to_string(),
            user_type: "INTERNAL".to_owned(),
            source: None,
            via: None,
            nid: None,
            aid: None,
        });
        let with = serde_json::to_value(bind("i", &base, &call, None, 0, 30, String::new())).unwrap();
        assert_eq!(with["caller"]["user_type"], "INTERNAL");
        assert!(with["caller"].get("source").is_none());
    }

    #[test]
    fn empty_body_hashes_the_empty_string() {
        let claims = bind("i", &install(BASE), &get("/x", None), None, 0, 30, String::new());
        assert_eq!(claims.body_sha256, "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU");
        assert_eq!(claims.hct, None);
    }

    #[test]
    fn hct_idk_and_ath_only_with_their_headers() {
        let base = install(BASE);
        let bare = bind("i", &base, &get("/x", None), None, 0, 30, String::new());
        assert_eq!((bare.hct, bare.idk, bare.ath), (None, None, None));
        let mut call = get("/x", None);
        call.method = Method::POST;
        call.body = Some(Body {
            content_type: "application/json",
            bytes: Bytes::from_static(b"{}"),
        });
        call.idempotency_key = Some("k1");
        let full = bind("i", &base, &call, Some("token"), 0, 30, String::new());
        assert_eq!(full.hct.as_deref(), Some("application/json"));
        assert_eq!(full.idk.as_deref(), Some("k1"));
        assert_eq!(full.ath, Some(kn_jose::sha256_b64url("token")));
        assert_eq!(full.body_sha256, kn_jose::sha256_b64url("{}"));
    }

    fn route_call(principal: bool) -> RouteCall<'static> {
        RouteCall {
            socket: false,
            method: Method::POST,
            path: "/routes/pay",
            query: None,
            body: Bytes::from_static(b"{}"),
            content_type: Some("application/json"),
            idempotency_key: None,
            caller: None,
            route: RouteClaim {
                key: "pay".into(),
                url: String::new(),
                client: None,
                ui: None,
                settings: None,
                acts_for: principal.then_some(kn_jose::call::ActsFor::Caller),
                deadline: None,
                guest_media_admission: None,
            },
            delegation: None,
            headers: Vec::new(),
            traceparent: None,
        }
    }

    /// Kn-dev spec p5/01 C25 (3): `pth` is the hash of the `Kn-Principal-Token` header, beside
    /// `ath`; a call without it has no `pth`.
    #[test]
    fn pth_is_the_hash_of_the_header() {
        let base = install(BASE);
        let call = route_call(true);
        let both = bind_route_with_principal(
            "i",
            &base,
            &call,
            Some("delegated"),
            Some("acting"),
            0,
            30,
            String::new(),
        );
        assert_eq!(both.ath, Some(kn_jose::sha256_b64url("delegated")));
        assert_eq!(both.pth, Some(kn_jose::sha256_b64url("acting")));
        let plain = bind_route("i", &base, &route_call(false), Some("principal"), 0, 30, String::new());
        assert_eq!(plain.pth, None);
        assert!(RESERVED.contains(&PRINCIPAL_TOKEN.as_str()));
    }

    /// Review finding 2: a body or header holding either token of a principal call is a
    /// reflection; a call without the principal token is not checked.
    #[test]
    fn reflected_tokens_are_found_in_bodies_and_headers() {
        let secret = |value: &str| Arc::new(kn_config::Secret::new(value.to_owned()));
        let sent = Sent {
            tokens: vec![secret("delegated-abc"), secret("acting-xyz")],
            principal_jti: Some("j".into()),
        };
        assert!(sent.carried_principal());
        assert!(sent.reflected_in(b"{\"t\":\"acting-xyz\"}"));
        assert!(sent.reflected_in(b"prefix delegated-abc"));
        assert!(!sent.reflected_in(b"acting-xy delegated-ab"));
        let mut headers = http::HeaderMap::new();
        headers.insert("location", HeaderValue::from_static("https://x.test/?t=acting-xyz"));
        assert!(sent.reflected_in_headers(&headers));
        headers.insert("location", HeaderValue::from_static("https://x.test/"));
        assert!(!sent.reflected_in_headers(&headers));
        let plain = Sent {
            tokens: vec![secret("principal")],
            principal_jti: None,
        };
        assert!(!plain.carried_principal());
        assert!(!plain.reflected_in(b"principal"));
        assert!(!format!("{sent:?}").contains("acting-xyz"));
    }

    #[test]
    fn the_token_goes_only_on_calls_that_may_use_the_api() {
        let without: Vec<CallKind> = CallKind::ALL.into_iter().filter(|k| !k.uses_api()).collect();
        assert_eq!(
            without,
            [
                CallKind::Health,
                CallKind::Disabled,
                CallKind::Uninstalled,
                CallKind::RouteSocket
            ]
        );
    }

    #[test]
    fn loopback_and_link_local_are_local() {
        for ip in [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::new(127, 1, 2, 3)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6("fe80::1".parse().unwrap_or(Ipv6Addr::UNSPECIFIED)),
            IpAddr::V6("::ffff:127.0.0.1".parse().unwrap_or(Ipv6Addr::UNSPECIFIED)),
            IpAddr::V6("::ffff:169.254.0.1".parse().unwrap_or(Ipv6Addr::UNSPECIFIED)),
        ] {
            assert!(is_local(ip), "{ip}");
        }
        for ip in [
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V6("2606:4700::1".parse().unwrap_or(Ipv6Addr::LOCALHOST)),
        ] {
            assert!(!is_local(ip), "{ip}");
        }
    }

    #[test]
    fn codes_are_the_contracts() {
        assert_eq!(CallError::Signing.code(), "MODULE_SIGNING_UNAVAILABLE");
        assert_eq!(CallError::Token.code(), "MODULE_TOKEN_UNAVAILABLE");
        assert_eq!(CallError::Invalid.code(), "MODULE_CALL_INVALID");
        assert_eq!(
            CallError::Egress(EgressError::Blocked(Blocked::Address)).code(),
            "DESTINATION_BLOCKED"
        );
        assert!(CallError::Token.is_transient());
        assert!(!CallError::Invalid.is_transient());
    }
}
