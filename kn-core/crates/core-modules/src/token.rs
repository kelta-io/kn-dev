//! Core's principal-token client (kn-dev spec p4/02 C20, C22). **Security path** (CODEOWNERS;
//! kn-dev CLAUDE.md rule 10): module-host code.
//!
//! Before a tenant-scoped module call that may use the API, core takes the install's token from
//! this per-replica cache. A token with less than half its lifetime left is replaced; one request
//! per install is in flight at a time. The request is RFC 7523 §2.1 on kn-identity's internal
//! listener: `POST /internal/oauth2/token` with `KN_INTERNAL_TOKEN` and a grant request signed by
//! the `principal-grant` ring's `current` key (`kn_jose::grant`). It has its own deadline
//! (`modules.principal-token.timeout-ms`), follows no redirect and reads at most 8 KiB.
//!
//! An install's entry is dropped on `kn.inval.principal.<userId>` ([`run`]), on the install's
//! `ConfigChanged` ([`TokenClient::drop_install`], slice 03's handler), on a `reloaded` delivery
//! and on any `401` from kn-identity. A token minted while an invalidation arrived is used for its
//! call and never cached. Tokens are [`Secret`] and are never logged.
//!
//! Kn-dev spec p5/01 C10: an acting route call takes a **delegated** token instead
//! ([`TokenClient::delegated`]): a delegation grant request (`kn-delegation-grant+jwt`, the same
//! ring and route) for the caller through the install's principal, bound to the caller's
//! credential. Its cache is keyed `(install, caller, source)`, reuses a token while more than half
//! its lifetime and more than the route's timeout are left, holds at most
//! `modules.delegated-token.cache-entries` (least recently used first out), and drops an entry on
//! the same events plus either user's invalidation and the source's revocation marker.
//!
//! Kn-dev spec p5/01 C24, C25: a route that declares `principal` also carries the install's
//! **acting principal token** ([`TokenClient::delegated_pair`]): an ordinary principal grant request
//! with the claim `acting` `{caller, tenant_module_id, route, max_exp}`, `max_exp` the delegated
//! token's expiry as core recorded it (the time core sent its request plus `expires_in`). The token
//! is the second half of the delegated token's cache entry, so every drop of the entry drops it,
//! and it never comes from or goes into the per-install principal cache. Each call checks only
//! the halves it sends: the principal half is minted and re-minted under the entry's single
//! flight, after the delegated half, and a stale principal half never re-mints the delegated
//! token of a call that does not send it (review finding 8). A principal half whose expiry leaves
//! no more than the route's `timeoutMs` is never sent (review finding 6).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kn_config::Live;
use kn_config::Secret;
use kn_jose::grant::{Acting, DelegationClaims, DelegationRequest, GrantClaims, GrantSource, JWT_BEARER};
use kn_nats::streams::KN_INVAL;
use kn_nats::{Broadcast, BroadcastSettings, Delivery, Nats};
use kn_settings::Settings;
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

use crate::ring::Purpose;
use crate::signing::Rings;

/// kn-identity's internal grant route (C19).
pub const TOKEN_PATH: &str = "/internal/oauth2/token";

/// The request's deadline setting (C22, C27).
pub const TIMEOUT: &str = "modules.principal-token.timeout-ms";

/// The deadline without a readable setting, and its bounds.
const TIMEOUT_DEFAULT_MS: u64 = 2_000;
const TIMEOUT_MIN_MS: u64 = 500;
const TIMEOUT_MAX_MS: u64 = 10_000;

/// The delegated-token cache's bound (kn-dev spec p5/01 C10, C19).
pub const DELEGATED_CACHE_ENTRIES: &str = "modules.delegated-token.cache-entries";

/// The bound without a readable setting, and its limits.
const DELEGATED_CACHE_DEFAULT: u64 = 10_000;
const DELEGATED_CACHE_MIN: u64 = 100;
const DELEGATED_CACHE_MAX: u64 = 100_000;

/// The largest answer read (C22).
pub const MAX_ANSWER: usize = 8 * 1024;

/// The principal invalidations this cache follows.
pub const INVAL_FILTER: &str = "kn.inval.principal.>";

/// The subject prefix before the user id.
const INVAL_PREFIX: &str = "kn.inval.principal.";

/// The broadcast consumer's name.
pub const INVAL_CONSUMER: &str = "kn-core-module-tokens";

/// Whose token: the install, its principal and the principal's tenant.
#[derive(Clone, Copy, Debug)]
pub struct TokenFor<'a> {
    /// The install id (the cache key).
    pub install: Uuid,
    /// The install's service principal (`platform_user.id`).
    pub principal: Uuid,
    /// The principal's tenant.
    pub tenant_id: Uuid,
    /// That tenant's slug: the grant's `aud` is `{issuer base}/{slug}`.
    pub tenant_slug: &'a str,
}

/// The caller's credential behind an acting route call (kn-dev spec p5/01 C7, C13): what the
/// edge signed as `cexp` with `cjti` or `cpid`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// An access token, by its `jti`.
    AccessToken {
        /// The token's `jti`.
        jti: String,
        /// Its `exp`, Unix seconds.
        expires_at: i64,
    },
    /// A PAT, by its id.
    Pat {
        /// The PAT's id.
        id: Uuid,
        /// Its `expiresAt`, Unix seconds.
        expires_at: i64,
    },
}

impl Source {
    /// Its expiry, Unix seconds.
    pub fn expires_at(&self) -> i64 {
        match self {
            Self::AccessToken { expires_at, .. } | Self::Pat { expires_at, .. } => *expires_at,
        }
    }

    /// Whether the source lives long enough at `now` (Unix seconds) to mint a delegated token
    /// for a call of `timeout`: kn-identity refuses one with less than C9's `min_lifetime` left,
    /// so core answers the caller before asking (kn-dev spec p5/14 C10).
    pub fn outlives(&self, now: i64, timeout: Duration) -> bool {
        self.expires_at().saturating_sub(now) >= min_lifetime(timeout)
    }

    /// The source's revocation key: `j.<jti>` or `pid.<id>` (kn-dev spec p5/01 C14, C15).
    pub fn marker(&self) -> String {
        match self {
            Self::AccessToken { jti, .. } => kn_revocation::jwt_key(jti),
            Self::Pat { id, .. } => kn_revocation::pat_id_key(&id.to_string()),
        }
    }

    fn grant(&self) -> GrantSource {
        match self {
            Self::AccessToken { jti, expires_at } => GrantSource::AccessToken {
                jti: jti.clone(),
                exp: *expires_at,
            },
            Self::Pat { id, expires_at } => GrantSource::Pat {
                id: id.to_string(),
                exp: *expires_at,
            },
        }
    }
}

/// Whom a delegated token is for (kn-dev spec p5/01 C10): the caller, through the install.
#[derive(Clone, Copy, Debug)]
pub struct DelegatedFor<'a> {
    /// The install, its principal, its tenant and that tenant's slug.
    pub install: TokenFor<'a>,
    /// The caller (`sub`).
    pub caller: Uuid,
    /// The caller's credential.
    pub source: &'a Source,
    /// The route's `timeoutMs`: the token must outlive it (C9's `min_lifetime`).
    pub timeout: Duration,
    /// The resource URI of a resource-token source (kn-dev spec p8/07 C6): the grant request's
    /// `claims.resource`, present exactly when the source is a resource token.
    pub resource: Option<&'a str>,
    /// The source's org assignment (kn-dev spec p9/02 R18): the grant request's
    /// `claims.org_assignment`. kn-identity mints only when it is the source's own binding.
    pub assignment: Uuid,
}

/// Why no token: the module call fails with [`TokenError::code`] and is never sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    /// The `principal-grant` ring is not loaded.
    #[error("module signing is unavailable")]
    Signing,
    /// The request failed, timed out or was refused. Transient: slices 04 and 05 retry it.
    #[error("the principal token is unavailable")]
    Unavailable,
}

impl TokenError {
    /// The module call's error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Signing => "MODULE_SIGNING_UNAVAILABLE",
            Self::Unavailable => "MODULE_TOKEN_UNAVAILABLE",
        }
    }
}

/// The instruments: `kn_module_principal_tokens_total{outcome}` and the grant requests signed.
#[derive(Clone, Debug)]
pub struct Metrics {
    tokens: Counter<u64>,
    delegated: Counter<u64>,
    acting: Counter<u64>,
    signed: Counter<u64>,
}

impl Metrics {
    /// The process's instruments.
    pub fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            tokens: meter
                .u64_counter("kn.module.principal_tokens")
                .with_description("Principal tokens by outcome: cached, minted, failed (spec p4/02 C26).")
                .build(),
            delegated: meter
                .u64_counter("kn.module.delegated_tokens")
                .with_description("Delegated tokens by outcome: cached, minted, failed (spec p5/01 C19).")
                .build(),
            acting: meter
                .u64_counter("kn.module.acting_principal_tokens")
                .with_description("Acting principal tokens by outcome: cached, minted, failed (spec p5/01 C28).")
                .build(),
            signed: meter
                .u64_counter("kn.module.calls_signed")
                .with_description("Assertions signed by purpose (spec p4/02 C26).")
                .build(),
        }
    }

    fn token(&self, outcome: &'static str) {
        self.tokens.add(1, &[KeyValue::new("outcome", outcome)]);
    }

    fn delegated(&self, outcome: &'static str) {
        self.delegated.add(1, &[KeyValue::new("outcome", outcome)]);
    }

    fn acting(&self, outcome: &'static str) {
        self.acting.add(1, &[KeyValue::new("outcome", outcome)]);
    }

    /// One assertion signed with `purpose`'s ring.
    pub fn signed(&self, purpose: Purpose) {
        self.signed.add(1, &[KeyValue::new("purpose", purpose.as_str())]);
    }
}

struct Entry {
    principal: Uuid,
    token: Arc<Secret<String>>,
    refresh_after: Instant,
    expires_at: jiff::Timestamp,
}

struct DelegatedEntry {
    principal: Uuid,
    token: Arc<Secret<String>>,
    refresh_after: Instant,
    expires: Instant,
    /// The delegated token's expiry as core recorded it, Unix seconds: when core sent the request
    /// plus `expires_in`, never later than the token's own `exp`. The acting principal token's
    /// `max_exp` (kn-dev spec p5/01 C25 (1)).
    expires_at: i64,
    /// The acting principal token minted for this delegated token (kn-dev spec p5/01 C25), when a
    /// `principal` route asked for one.
    acting: Option<ActingHalf>,
    /// The last use, for the least-recently-used eviction.
    used: u64,
}

/// The acting principal token of a delegated entry (kn-dev spec p5/01 C25).
struct ActingHalf {
    token: Arc<Secret<String>>,
    refresh_after: Instant,
    expires: Instant,
    jti: Option<String>,
}

/// The two tokens of a `principal` route's call (kn-dev spec p5/01 C25).
#[derive(Clone)]
pub struct Pair {
    /// The caller's delegated token: `Kn-Access-Token`.
    pub delegated: Arc<Secret<String>>,
    /// The install's acting principal token: `Kn-Principal-Token`.
    pub principal: Arc<Secret<String>>,
    /// The acting principal token's `jti`, for the call's log line and span (review finding 5).
    pub principal_jti: Option<String>,
}

impl std::fmt::Debug for Pair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pair")
            .field("principal_jti", &self.principal_jti)
            .finish_non_exhaustive()
    }
}

/// The `jti` of a JWT this process received from kn-identity, read without checking it: only for
/// the log line and span of the call that sends it (review finding 5). `None` when it does not
/// decode.
pub fn jti_of(token: &str) -> Option<String> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("jti")?.as_str().map(str::to_owned)
}

/// `(install, caller, source)`, the source by its identity, its revocation key ([`Source::marker`]:
/// `j.<jti>` or `pid.<id>`), never by its expiry: one credential is one key (kn-dev spec p5/01 C10).
type DelegatedKey = (Uuid, Uuid, String);

struct Inner {
    http: reqwest::Client,
    endpoint: Url,
    internal_token: Secret<String>,
    issuer_base: String,
    rings: Rings,
    settings: Settings,
    metrics: Metrics,
    cache: Mutex<HashMap<Uuid, Entry>>,
    flights: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    /// Delegated tokens (kn-dev spec p5/01 C10), bounded by [`DELEGATED_CACHE_ENTRIES`].
    delegated: Mutex<HashMap<DelegatedKey, DelegatedEntry>>,
    delegated_flights: Mutex<HashMap<DelegatedKey, Arc<tokio::sync::Mutex<()>>>>,
    /// The use counter behind [`DelegatedEntry::used`].
    uses: AtomicU64,
    /// Bumped by every drop: a mint that saw another value is not cached.
    epoch: AtomicU64,
    /// Set once the invalidation consumer is subscribed ([`run`]): until then nothing is cached,
    /// since an invalidation could pass unseen.
    following: AtomicBool,
}

/// The per-replica principal-token cache.
#[derive(Clone)]
pub struct TokenClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TokenClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenClient")
            .field("endpoint", &self.inner.endpoint.as_str())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Answer {
    access_token: String,
    token_type: String,
    expires_in: u64,
}

/// The grant's `aud`: the issuer of the principal's tenant.
fn audience(issuer_base: &str, slug: &str) -> String {
    format!("{issuer_base}/{slug}")
}

impl TokenClient {
    /// The client of kn-identity's internal listener `identity` (`KN_IDENTITY_INTERNAL_URL`, or
    /// `kn serve`'s loopback listener), sending `internal_token`. `issuer_base` is
    /// `KELTA_AUTH_ISSUER_URI`.
    pub fn new(
        identity: &Url,
        internal_token: Secret<String>,
        issuer_base: &str,
        rings: Rings,
        settings: Settings,
        metrics: Metrics,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("the token client: {e}"))?;
        let endpoint = identity
            .join(TOKEN_PATH)
            .map_err(|e| format!("KN_IDENTITY_INTERNAL_URL: {e}"))?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                endpoint,
                internal_token,
                issuer_base: issuer_base.trim_end_matches('/').to_owned(),
                rings,
                settings,
                metrics,
                cache: Mutex::new(HashMap::new()),
                flights: Mutex::new(HashMap::new()),
                delegated: Mutex::new(HashMap::new()),
                delegated_flights: Mutex::new(HashMap::new()),
                uses: AtomicU64::new(0),
                epoch: AtomicU64::new(0),
                following: AtomicBool::new(false),
            }),
        })
    }

    /// The metrics this client counts on.
    pub fn metrics(&self) -> &Metrics {
        &self.inner.metrics
    }

    fn cached(&self, who: &TokenFor<'_>) -> Option<(Arc<Secret<String>>, jiff::Timestamp)> {
        let cache = self.inner.cache.lock().ok()?;
        cache
            .get(&who.install)
            .filter(|entry| entry.principal == who.principal && Instant::now() < entry.refresh_after)
            .map(|entry| (entry.token.clone(), entry.expires_at))
    }

    fn flight(&self, install: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        match self.inner.flights.lock() {
            Ok(mut flights) => flights.entry(install).or_default().clone(),
            Err(_) => Arc::default(),
        }
    }

    /// The token of `who`'s principal: cached until half its lifetime, else minted.
    pub async fn token(&self, who: &TokenFor<'_>) -> Result<Arc<Secret<String>>, TokenError> {
        self.token_expiring(who).await.map(|(token, _)| token)
    }

    /// [`Self::token`] with when the token expires (kn-dev spec p4/04 C14: a task heartbeat hands
    /// the module its current token and tells it how long it lasts).
    pub async fn token_expiring(
        &self,
        who: &TokenFor<'_>,
    ) -> Result<(Arc<Secret<String>>, jiff::Timestamp), TokenError> {
        if let Some(token) = self.cached(who) {
            self.inner.metrics.token("cached");
            return Ok(token);
        }
        let flight = self.flight(who.install);
        let _one = flight.lock().await;
        if let Some(token) = self.cached(who) {
            self.inner.metrics.token("cached");
            return Ok(token);
        }
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        let started = Instant::now();
        let minted_at = jiff::Timestamp::now();
        match self.mint(who).await {
            Ok((token, lifetime)) => {
                self.inner.metrics.token("minted");
                let token = Arc::new(token);
                let expires_at = jiff::SignedDuration::try_from(lifetime)
                    .ok()
                    .and_then(|lifetime| minted_at.checked_add(lifetime).ok())
                    .unwrap_or(minted_at);
                if let Ok(mut cache) = self.inner.cache.lock()
                    && self.inner.following.load(Ordering::SeqCst)
                    && self.inner.epoch.load(Ordering::SeqCst) == epoch
                {
                    cache.insert(
                        who.install,
                        Entry {
                            principal: who.principal,
                            token: token.clone(),
                            refresh_after: started + lifetime / 2,
                            expires_at,
                        },
                    );
                }
                Ok((token, expires_at))
            }
            Err(error) => {
                self.inner.metrics.token("failed");
                Err(error)
            }
        }
    }

    fn timeout(&self) -> Duration {
        let ms = self
            .inner
            .settings
            .platform()
            .u64_or(TIMEOUT, TIMEOUT_DEFAULT_MS)
            .clamp(TIMEOUT_MIN_MS, TIMEOUT_MAX_MS);
        Duration::from_millis(ms)
    }

    async fn mint(&self, who: &TokenFor<'_>) -> Result<(Secret<String>, Duration), TokenError> {
        let ring = self
            .inner
            .rings
            .ring(Purpose::PrincipalGrant)
            .ok_or(TokenError::Signing)?;
        let claims = GrantClaims::new(
            &who.principal.to_string(),
            &who.tenant_id.to_string(),
            &audience(&self.inner.issuer_base, who.tenant_slug),
            jiff::Timestamp::now().as_second(),
            Uuid::new_v4().to_string(),
        );
        let assertion = Secret::new(claims.sign(ring.current()).map_err(|_| TokenError::Signing)?);
        self.inner.metrics.signed(Purpose::PrincipalGrant);
        self.exchange(assertion, who.install, who.principal, "principal").await
    }

    /// RFC 7523 §2.1 on kn-identity's internal grant route: `assertion` for an access token.
    async fn exchange(
        &self,
        assertion: Secret<String>,
        install: Uuid,
        principal: Uuid,
        kind: &'static str,
    ) -> Result<(Secret<String>, Duration), TokenError> {
        let body = Secret::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", JWT_BEARER)
                .append_pair("assertion", assertion.expose())
                .finish(),
        );
        drop(assertion);
        let call = async {
            let mut response = self
                .inner
                .http
                .post(self.inner.endpoint.clone())
                .header(
                    "authorization",
                    format!("Bearer {}", self.inner.internal_token.expose()),
                )
                .header("content-type", "application/x-www-form-urlencoded")
                .header("accept", "application/json")
                .body(body.expose().clone())
                .send()
                .await
                .map_err(|_| TokenError::Unavailable)?;
            let status = response.status().as_u16();
            if status == 401 {
                self.drop_install(install);
            }
            if status != 200 {
                tracing::warn!(
                    target: "security",
                    action = "module_token.refused",
                    install = %install,
                    principal = %principal,
                    kind,
                    status,
                    "kn-identity refused a module token"
                );
                return Err(TokenError::Unavailable);
            }
            let mut read = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| TokenError::Unavailable)? {
                if read.len() + chunk.len() > MAX_ANSWER {
                    return Err(TokenError::Unavailable);
                }
                read.extend_from_slice(&chunk);
            }
            let read = Secret::new(read);
            let answer: Answer = serde_json::from_slice(read.expose()).map_err(|_| TokenError::Unavailable)?;
            if !answer.token_type.eq_ignore_ascii_case("bearer")
                || answer.expires_in == 0
                || answer.access_token.is_empty()
            {
                return Err(TokenError::Unavailable);
            }
            Ok((Secret::new(answer.access_token), Duration::from_secs(answer.expires_in)))
        };
        tokio::time::timeout(self.timeout(), call)
            .await
            .map_err(|_| TokenError::Unavailable)?
    }

    fn delegated_bound(&self) -> usize {
        let bound = self
            .inner
            .settings
            .platform()
            .u64_or(DELEGATED_CACHE_ENTRIES, DELEGATED_CACHE_DEFAULT)
            .clamp(DELEGATED_CACHE_MIN, DELEGATED_CACHE_MAX);
        usize::try_from(bound).unwrap_or(usize::MAX)
    }

    fn delegated_cached(&self, key: &DelegatedKey, who: &DelegatedFor<'_>) -> Option<(Arc<Secret<String>>, i64)> {
        let mut cache = self.inner.delegated.lock().ok()?;
        let now = Instant::now();
        let entry = cache.get_mut(key)?;
        // C10 (4): reused while more than half its lifetime and more than the route's timeout
        // are left.
        let usable = entry.principal == who.install.principal
            && now < entry.refresh_after
            && entry.expires.saturating_duration_since(now) > who.timeout;
        if !usable {
            return None;
        }
        entry.used = self.inner.uses.fetch_add(1, Ordering::SeqCst);
        Some((entry.token.clone(), entry.expires_at))
    }

    fn delegated_flight(&self, key: &DelegatedKey) -> Arc<tokio::sync::Mutex<()>> {
        match self.inner.delegated_flights.lock() {
            Ok(mut flights) => {
                // Flights of keys no longer cached are dropped once nobody waits on them.
                flights.retain(|_, flight| Arc::strong_count(flight) > 1);
                flights.entry(key.clone()).or_default().clone()
            }
            Err(_) => Arc::default(),
        }
    }

    /// The delegated token of `who` (kn-dev spec p5/01 C7, C10): the caller's, through the
    /// install's principal, bound to the caller's credential. Cached per `(install, caller,
    /// source)`; never the principal token.
    pub async fn delegated(&self, who: &DelegatedFor<'_>) -> Result<Arc<Secret<String>>, TokenError> {
        let key: DelegatedKey = (who.install.install, who.caller, who.source.marker());
        if let Some((token, _)) = self.delegated_cached(&key, who) {
            self.inner.metrics.delegated("cached");
            return Ok(token);
        }
        let flight = self.delegated_flight(&key);
        let _one = flight.lock().await;
        self.delegated_in_flight(&key, who).await.map(|(token, _)| token)
    }

    /// The cached delegated token of `key`, or a new one; the caller holds the key's flight.
    /// Answers the token and its recorded expiry (Unix seconds).
    async fn delegated_in_flight(
        &self,
        key: &DelegatedKey,
        who: &DelegatedFor<'_>,
    ) -> Result<(Arc<Secret<String>>, i64), TokenError> {
        if let Some(cached) = self.delegated_cached(key, who) {
            self.inner.metrics.delegated("cached");
            return Ok(cached);
        }
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        let started = Instant::now();
        let sent_at = jiff::Timestamp::now().as_second();
        match self.mint_delegated(who).await {
            Ok((token, lifetime)) => {
                self.inner.metrics.delegated("minted");
                let token = Arc::new(token);
                let expires_at = sent_at.saturating_add(i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX));
                if let Ok(mut cache) = self.inner.delegated.lock()
                    && self.inner.following.load(Ordering::SeqCst)
                    && self.inner.epoch.load(Ordering::SeqCst) == epoch
                {
                    let bound = self.delegated_bound();
                    while cache.len() >= bound {
                        let Some(oldest) = cache.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone()) else {
                            break;
                        };
                        cache.remove(&oldest);
                    }
                    cache.insert(
                        key.clone(),
                        DelegatedEntry {
                            principal: who.install.principal,
                            token: token.clone(),
                            refresh_after: started + lifetime / 2,
                            expires: started + lifetime,
                            expires_at,
                            acting: None,
                            used: self.inner.uses.fetch_add(1, Ordering::SeqCst),
                        },
                    );
                }
                Ok((token, expires_at))
            }
            Err(error) => {
                self.inner.metrics.delegated("failed");
                Err(error)
            }
        }
    }

    fn acting_cached(&self, key: &DelegatedKey, who: &DelegatedFor<'_>) -> Option<Pair> {
        let mut cache = self.inner.delegated.lock().ok()?;
        let now = Instant::now();
        let entry = cache.get_mut(key)?;
        let delegated = entry.principal == who.install.principal
            && now < entry.refresh_after
            && entry.expires.saturating_duration_since(now) > who.timeout;
        let half = entry.acting.as_ref()?;
        let acting = now < half.refresh_after && half.expires.saturating_duration_since(now) > who.timeout;
        if !delegated || !acting {
            return None;
        }
        entry.used = self.inner.uses.fetch_add(1, Ordering::SeqCst);
        Some(Pair {
            delegated: entry.token.clone(),
            principal: half.token.clone(),
            principal_jti: half.jti.clone(),
        })
    }

    /// The delegated token and the acting principal token of a `principal` route's call (kn-dev
    /// spec p5/01 C24, C25): one cache entry, the delegated half first, the principal half under
    /// the entry's single flight with `max_exp` the delegated half's recorded expiry. Either
    /// failing fails the call: never only one of the two (C25 (2)).
    pub async fn delegated_pair(&self, who: &DelegatedFor<'_>, route: &str) -> Result<Pair, TokenError> {
        let key: DelegatedKey = (who.install.install, who.caller, who.source.marker());
        if let Some(pair) = self.acting_cached(&key, who) {
            self.inner.metrics.delegated("cached");
            self.inner.metrics.acting("cached");
            return Ok(pair);
        }
        let flight = self.delegated_flight(&key);
        let _one = flight.lock().await;
        if let Some(pair) = self.acting_cached(&key, who) {
            self.inner.metrics.delegated("cached");
            self.inner.metrics.acting("cached");
            return Ok(pair);
        }
        let (delegated, max_exp) = self.delegated_in_flight(&key, who).await?;
        // Review finding 6: a token that cannot outlive the route's timeout is never sent.
        let now = jiff::Timestamp::now().as_second();
        if !outlives_route(max_exp, now, who.timeout) {
            self.inner.metrics.acting("failed");
            return Err(TokenError::Unavailable);
        }
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        let started = Instant::now();
        let (token, lifetime) = match self.mint_acting(who, route, max_exp).await {
            Ok(minted) => minted,
            Err(error) => {
                self.inner.metrics.acting("failed");
                return Err(error);
            }
        };
        if lifetime <= who.timeout {
            self.inner.metrics.acting("failed");
            return Err(TokenError::Unavailable);
        }
        self.inner.metrics.acting("minted");
        let principal = Arc::new(token);
        let principal_jti = jti_of(principal.expose());
        // Kept only beside the very delegated token it was minted for, and only while no drop ran.
        if let Ok(mut cache) = self.inner.delegated.lock()
            && self.inner.epoch.load(Ordering::SeqCst) == epoch
            && let Some(entry) = cache.get_mut(&key)
            && Arc::ptr_eq(&entry.token, &delegated)
        {
            entry.acting = Some(ActingHalf {
                token: principal.clone(),
                refresh_after: started + lifetime / 2,
                expires: started + lifetime,
                jti: principal_jti.clone(),
            });
        }
        Ok(Pair {
            delegated,
            principal,
            principal_jti,
        })
    }

    async fn mint_acting(
        &self,
        who: &DelegatedFor<'_>,
        route: &str,
        max_exp: i64,
    ) -> Result<(Secret<String>, Duration), TokenError> {
        let ring = self
            .inner
            .rings
            .ring(Purpose::PrincipalGrant)
            .ok_or(TokenError::Signing)?;
        let claims = GrantClaims::new(
            &who.install.principal.to_string(),
            &who.install.tenant_id.to_string(),
            &audience(&self.inner.issuer_base, who.install.tenant_slug),
            jiff::Timestamp::now().as_second(),
            Uuid::new_v4().to_string(),
        )
        .acting(Acting {
            caller: who.caller.to_string(),
            tenant_module_id: who.install.install.to_string(),
            route: route.to_owned(),
            max_exp,
        });
        let assertion = Secret::new(claims.sign(ring.current()).map_err(|_| TokenError::Signing)?);
        self.inner.metrics.signed(Purpose::PrincipalGrant);
        self.exchange(
            assertion,
            who.install.install,
            who.install.principal,
            "acting-principal",
        )
        .await
    }

    async fn mint_delegated(&self, who: &DelegatedFor<'_>) -> Result<(Secret<String>, Duration), TokenError> {
        let ring = self
            .inner
            .rings
            .ring(Purpose::PrincipalGrant)
            .ok_or(TokenError::Signing)?;
        let caller = who.caller.to_string();
        let principal = who.install.principal.to_string();
        let tenant = who.install.tenant_id.to_string();
        let install = who.install.install.to_string();
        let assignment = who.assignment.to_string();
        let aud = audience(&self.inner.issuer_base, who.install.tenant_slug);
        let claims = DelegationClaims::new(
            DelegationRequest {
                caller: &caller,
                principal: &principal,
                tenant_id: &tenant,
                tenant_module_id: &install,
                audience: &aud,
                source: who.source.grant(),
                org_assignment: &assignment,
                min_lifetime: min_lifetime(who.timeout),
                resource: who.resource,
            },
            jiff::Timestamp::now().as_second(),
            Uuid::new_v4().to_string(),
        );
        let assertion = Secret::new(
            ring.current()
                .sign(kn_jose::grant::DELEGATION_TYP, &claims)
                .map_err(|_| TokenError::Signing)?,
        );
        self.inner.metrics.signed(Purpose::PrincipalGrant);
        self.exchange(assertion, who.install.install, who.install.principal, "delegated")
            .await
    }

    /// Drops the delegated tokens whose source's revocation key is `marker` (kn-dev spec p5/01
    /// C10 (4): the source's marker in core's revocation view).
    pub fn drop_source(&self, marker: &str) {
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut cache) = self.inner.delegated.lock() {
            cache.retain(|(_, _, source), _| source != marker);
        }
    }

    /// How many drops the cache has seen: every invalidation, `reloaded` delivery, lost
    /// connection, install drop and source marker counts one, whether or not it removed an entry.
    /// Read-only; a test reads it to tell a drop it caused from one a late delivery caused.
    pub fn drops(&self) -> u64 {
        self.inner.epoch.load(Ordering::SeqCst)
    }

    /// The number of cached delegated tokens.
    pub fn delegated_len(&self) -> usize {
        self.inner.delegated.lock().map(|cache| cache.len()).unwrap_or(0)
    }

    fn drop_where(
        &self,
        keep: impl Fn(&Uuid, &Entry) -> bool,
        keep_delegated: impl Fn(&DelegatedKey, &DelegatedEntry) -> bool,
    ) {
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut cache) = self.inner.cache.lock() {
            cache.retain(|install, entry| keep(install, entry));
        }
        if let Ok(mut cache) = self.inner.delegated.lock() {
            cache.retain(|key, entry| keep_delegated(key, entry));
        }
    }

    /// Drops the tokens of `user` (`kn.inval.principal.<userId>`): its principal token, and
    /// every delegated token where it is the caller or the principal (kn-dev spec p5/01 C10).
    pub fn drop_principal(&self, user: Uuid) {
        self.drop_where(
            |_, entry| entry.principal != user,
            |(_, caller, _), entry| *caller != user && entry.principal != user,
        );
    }

    /// Drops `install`'s tokens (its `ConfigChanged`, or a `401` from kn-identity).
    pub fn drop_install(&self, install: Uuid) {
        self.drop_where(|id, _| *id != install, |(id, _, _), _| *id != install);
    }

    /// Drops every token (`reloaded`).
    pub fn drop_all(&self) {
        self.drop_where(|_, _| false, |_, _| false);
    }

    /// Marks the cache as following principal invalidations: [`run`] calls it once subscribed; a
    /// test that delivers invalidations itself calls it too.
    pub fn follow(&self) {
        self.inner.following.store(true, Ordering::SeqCst);
    }

    /// The number of cached tokens.
    pub fn len(&self) -> usize {
        self.inner.cache.lock().map(|cache| cache.len()).unwrap_or(0)
    }

    /// `true` when no token is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The handler of the `kn.inval.principal.>` broadcast. A subject without a user id drops
    /// everything (fail safe).
    pub fn on_inval(&self, delivery: &Delivery) {
        match delivery {
            Delivery::Reloaded => self.drop_all(),
            Delivery::Message(message) => match message
                .subject
                .strip_prefix(INVAL_PREFIX)
                .and_then(|id| Uuid::try_parse(id).ok())
            {
                Some(user) => self.drop_principal(user),
                None => self.drop_all(),
            },
        }
    }
}

/// Review finding 6: whether a token whose latest expiry is `max_exp` leaves more than the route's
/// `timeout` at `now` (Unix seconds).
pub fn outlives_route(max_exp: i64, now: i64, timeout: Duration) -> bool {
    let left = max_exp.saturating_sub(now);
    left > 0 && Duration::from_secs(u64::try_from(left).unwrap_or(0)) > timeout
}

/// Subscribes to principal invalidations on `KN_INVAL`, before the first token is minted.
pub async fn subscribe(
    nats: &Nats,
    settings: impl Into<Live<BroadcastSettings>>,
    cancel: &CancellationToken,
) -> kn_nats::Result<Broadcast> {
    Broadcast::subscribe(
        nats,
        KN_INVAL,
        vec![INVAL_FILTER.to_owned()],
        INVAL_CONSUMER,
        settings,
        cancel,
    )
    .await
}

/// Applies invalidations to `tokens` until `cancel` fires. A lost connection drops every token.
pub async fn run(broadcast: Broadcast, tokens: TokenClient, cancel: CancellationToken) {
    tokens.follow();
    let on_loss = tokens.clone();
    broadcast
        .with_invalidation(Arc::new(move || on_loss.drop_all()))
        .run(cancel, |delivery| {
            tokens.on_inval(&delivery);
            async { Ok::<(), std::convert::Infallible>(()) }
        })
        .await;
}

/// C9's `min_lifetime`: the route's timeout rounded up to whole seconds, at least one.
fn min_lifetime(timeout: Duration) -> i64 {
    let seconds = timeout.as_millis().div_ceil(1000).max(1);
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review finding 6: an acting principal token goes only when its `max_exp` outlives the
    /// route's timeout.
    #[test]
    fn a_principal_token_must_outlive_the_route() {
        let timeout = Duration::from_millis(30_000);
        assert!(outlives_route(1_031, 1_000, timeout));
        assert!(!outlives_route(1_030, 1_000, timeout));
        assert!(!outlives_route(900, 1_000, timeout));
    }

    #[test]
    fn jti_of_reads_the_payload_and_nothing_else() {
        use base64::Engine as _;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"jti":"abc"}"#);
        assert_eq!(jti_of(&format!("h.{payload}.s")).as_deref(), Some("abc"));
        assert_eq!(jti_of("opaque"), None);
        assert_eq!(jti_of("h.!!.s"), None);
    }

    #[test]
    fn a_source_outlives_the_call_by_min_lifetime() {
        let source = |expires_at| Source::Pat {
            id: Uuid::nil(),
            expires_at,
        };
        let timeout = Duration::from_millis(30_000);
        assert!(source(1_030).outlives(1_000, timeout));
        assert!(!source(1_029).outlives(1_000, timeout));
        assert!(!source(900).outlives(1_000, timeout));
        let access = Source::AccessToken {
            jti: "j".into(),
            expires_at: 1_001,
        };
        assert!(access.outlives(1_000, Duration::from_millis(1)));
        assert!(!access.outlives(1_001, Duration::from_millis(1)));
    }

    #[test]
    fn min_lifetime_rounds_up() {
        assert_eq!(min_lifetime(Duration::from_millis(1)), 1);
        assert_eq!(min_lifetime(Duration::from_millis(1000)), 1);
        assert_eq!(min_lifetime(Duration::from_millis(1001)), 2);
        assert_eq!(min_lifetime(Duration::from_secs(30)), 30);
    }

    #[test]
    fn a_source_names_its_marker() {
        let id = Uuid::nil();
        assert_eq!(
            Source::AccessToken {
                jti: "abc".into(),
                expires_at: 1
            }
            .marker(),
            kn_revocation::jwt_key("abc")
        );
        assert_eq!(
            Source::Pat { id, expires_at: 1 }.marker(),
            kn_revocation::pat_id_key(&id.to_string())
        );
    }

    #[test]
    fn the_audience_is_the_tenants_issuer() {
        assert_eq!(
            audience("https://auth.example.com", "t1"),
            "https://auth.example.com/t1"
        );
    }

    #[test]
    fn codes_are_the_contracts() {
        assert_eq!(TokenError::Signing.code(), "MODULE_SIGNING_UNAVAILABLE");
        assert_eq!(TokenError::Unavailable.code(), "MODULE_TOKEN_UNAVAILABLE");
    }
}
