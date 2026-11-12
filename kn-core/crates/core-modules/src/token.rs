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

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kn_config::Live;
use kn_config::Secret;
use kn_jose::grant::{GrantClaims, JWT_BEARER};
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
            signed: meter
                .u64_counter("kn.module.calls_signed")
                .with_description("Assertions signed by purpose (spec p4/02 C26).")
                .build(),
        }
    }

    fn token(&self, outcome: &'static str) {
        self.tokens.add(1, &[KeyValue::new("outcome", outcome)]);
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
        let assertion = claims.sign(ring.current()).map_err(|_| TokenError::Signing)?;
        self.inner.metrics.signed(Purpose::PrincipalGrant);
        let body = Secret::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", JWT_BEARER)
                .append_pair("assertion", &assertion)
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
                self.drop_install(who.install);
            }
            if status != 200 {
                tracing::warn!(
                    target: "security",
                    action = "module_token.refused",
                    install = %who.install,
                    principal = %who.principal,
                    status,
                    "kn-identity refused a principal token"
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

    fn drop_where(&self, keep: impl Fn(&Uuid, &Entry) -> bool) {
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut cache) = self.inner.cache.lock() {
            cache.retain(|install, entry| keep(install, entry));
        }
    }

    /// Drops the tokens of `user` (`kn.inval.principal.<userId>`).
    pub fn drop_principal(&self, user: Uuid) {
        self.drop_where(|_, entry| entry.principal != user);
    }

    /// Drops `install`'s token (its `ConfigChanged`, or a `401` from kn-identity).
    pub fn drop_install(&self, install: Uuid) {
        self.drop_where(|id, _| *id != install);
    }

    /// Drops every token (`reloaded`).
    pub fn drop_all(&self) {
        self.drop_where(|_, _| false);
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

#[cfg(test)]
mod tests {
    use super::*;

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
