//! Core's `principal-grant` keys (kn-dev spec p4/02 C20 (4)): the keys kn-identity verifies the
//! service-token grant request with, read from core's `GET /internal/modules/principal-grant-jwks`
//! (that ring's `next`, `current` and `previous`).
//!
//! - **The source** ([`CoreKeySource`]) calls core through [`CoreApi::principal_grant_jwks`]:
//!   `KN_INTERNAL_TOKEN`, the deadline `identity.core-call.timeout-ms`, no redirect and a 64 KiB
//!   cap ([`kn_jose::jwk::MAX_JWKS_BYTES`]). Core answers `Cache-Control: no-store`, so the set
//!   carries no `max-age`.
//! - **The cache** is kn-jose's [`JwksCache`] with [`intervals`]: a set older than
//!   `identity.core-keys.refresh-interval-seconds` is refreshed before a lookup uses it (the
//!   backstop), and an unknown `kid` starts one refresh at most once per
//!   `identity.core-keys.min-refresh-interval-seconds`, single-flight. While the last refresh failed
//!   an unknown `kid` is [`kn_jose::KeyLookup::Unavailable`]: the grant answers `503`.
//! - **Rule 3**: a `ConfigChanged` for [`MODULE_SIGNING_KEYS`] (a rotation; `reloaded` deliveries
//!   included) refetches at once ([`on_config_changed`], registered in [`crate::wiring::dispatcher`]).
//!   A successful fetch replaces the whole set, so a `kid` the answer no longer lists is dropped.
//!   A failed fetch keeps the set. For a `module-signing-keys` event it fails the delivery, which
//!   the consumer retries as a `reloaded` delivery. A failed `reloaded` refetch is logged and not
//!   returned: the backstop and the unknown-`kid` refresh cover it. Returning it would make every
//!   `reloaded` delivery fail while core cannot answer. The consumer would then retry without end,
//!   rebuilding every registry and waking the tenant sweep on each retry.
//! - **Metrics** (C26): `kn_identity_core_keys_refresh_failed_total` counts each failed or unusable
//!   fetch; `kn_identity_core_keys_age_seconds` is the time since the last good one.

use std::sync::Arc;

use kn_jose::cache::{FetchError, Fetched, Intervals, JwksCache, KeySource};
use kn_jose::jwk::KeySet;
use kn_nats::config::ConfigDelivery;

use crate::core_client::CoreApi;
use crate::settings::Values;

/// The platform config collection core broadcasts when a signing ring changes (kn-dev spec p4/02
/// C3).
pub const MODULE_SIGNING_KEYS: &str = "module-signing-keys";

/// Fetches core's `principal-grant` JWKS through the core client.
pub struct CoreKeySource {
    core: Arc<dyn CoreApi>,
}

impl std::fmt::Debug for CoreKeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreKeySource").finish_non_exhaustive()
    }
}

impl CoreKeySource {
    /// A source over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self { core }
    }
}

impl KeySource for CoreKeySource {
    async fn fetch(&self) -> Result<Fetched, FetchError> {
        let body = match self.core.principal_grant_jwks().await {
            Ok(body) => body,
            Err(error) => {
                crate::metrics::core_keys_refresh_failed();
                return Err(FetchError(error.to_string()));
            }
        };
        // The cache parses it again; this parse only tells a good fetch from an unusable one.
        if let Err(error) = KeySet::parse(&body) {
            crate::metrics::core_keys_refresh_failed();
            return Err(FetchError(error.to_string()));
        }
        crate::metrics::core_keys_loaded();
        Ok(Fetched {
            body: body.to_vec(),
            max_age: None,
        })
    }
}

/// kn-identity's copy of core's `principal-grant` keys.
pub type CoreKeys = JwksCache<CoreKeySource>;

/// An empty cache over `core`: the first lookup loads it.
pub fn cache(core: Arc<dyn CoreApi>) -> Arc<CoreKeys> {
    Arc::new(JwksCache::new(CoreKeySource::new(core)))
}

/// The cache's intervals from the platform values, read per lookup.
pub fn intervals(values: &Values) -> Intervals {
    Intervals {
        refresh: values.core_keys_refresh(),
        min_refresh: values.core_keys_min_refresh(),
    }
}

/// The `ConfigChanged` handler for [`MODULE_SIGNING_KEYS`] (rule 3): one refresh now. A failure
/// keeps the current set. For a `module-signing-keys` event the failure is returned, so the
/// consumer retries it (as a `reloaded` delivery). For a `reloaded` delivery the failure is only
/// logged (module docs).
///
/// # Errors
///
/// For a `module-signing-keys` event: the fetch failed or answered no usable set.
pub async fn on_config_changed(keys: &CoreKeys, delivery: &ConfigDelivery) -> Result<(), kn_jose::cache::RefreshError> {
    let reloaded = delivery.is_reloaded();
    match keys.refresh().await {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::warn!(%error, reloaded, "core's principal-grant keys were not refetched; the current set is kept");
            if reloaded { Ok(()) } else { Err(error) }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_config::Secret;
    use kn_jose::KeyLookup;
    use kn_jose::jws::SigningKey;
    use kn_nats::config::ConfigChange;
    use uuid::Uuid;

    use super::*;
    use crate::core_client::HttpCore;
    use crate::testing::{harness, lazy_db};

    const INTERVALS: Intervals = Intervals {
        refresh: Duration::from_secs(300),
        min_refresh: Duration::from_secs(10),
    };

    /// C20 (4), rule 3: a `ConfigChanged` for `module-signing-keys` refetches at once, and a
    /// `kid` core's answer no longer lists is dropped; a `reloaded` delivery refetches too.
    #[tokio::test]
    async fn config_changed_refetches_and_drops_a_discarded_kid() {
        let h = harness(lazy_db()).await;
        let (old, _) = SigningKey::generate().unwrap();
        let (new, _) = SigningKey::generate().unwrap();
        h.core.serve_grant_keys(&[&old]);
        let keys = &h.state.core_keys;
        assert!(matches!(keys.key(old.kid(), INTERVALS).await, KeyLookup::Found(_)));
        let fetches = h.core.grant_key_fetches();
        // A rotation: `new` is listed, `old` is discarded.
        h.core.serve_grant_keys(&[&new]);
        let dispatcher = crate::wiring::dispatcher(
            &h.state.settings,
            &h.state.tenants,
            Arc::new(tokio::sync::Notify::new()),
            &h.state.hasher,
            keys,
            &h.state.job_calls,
        );
        let delivery =
            kn_nats::testing::config_delivery(MODULE_SIGNING_KEYS, None, Uuid::now_v7(), ConfigChange::Updated);
        dispatcher.deliver(delivery).await.unwrap();
        assert_eq!(h.core.grant_key_fetches(), fetches + 1, "the delivery refetched");
        assert!(matches!(keys.key(new.kid(), INTERVALS).await, KeyLookup::Found(_)));
        // The dropped kid is unknown: its one refetch finds it gone, and within the minimum
        // interval a second lookup starts none.
        let after = h.core.grant_key_fetches();
        assert_eq!(keys.key(old.kid(), INTERVALS).await, KeyLookup::Unknown);
        assert_eq!(h.core.grant_key_fetches(), after + 1);
        assert_eq!(keys.key(old.kid(), INTERVALS).await, KeyLookup::Unknown);
        assert_eq!(h.core.grant_key_fetches(), after + 1);
        // A `reloaded` delivery (the backstop, a reconnect) refetches as well.
        h.core.serve_grant_keys(&[&old, &new]);
        dispatcher.deliver(kn_nats::testing::reloaded_delivery()).await.unwrap();
        let set = keys.set().unwrap();
        assert!(set.get(old.kid()).is_some() && set.get(new.kid()).is_some());
        // Another collection's delivery does not.
        let fetched = h.core.grant_key_fetches();
        let other = kn_nats::testing::config_delivery("tiers", None, Uuid::now_v7(), ConfigChange::Updated);
        let _ = dispatcher.deliver(other).await;
        assert_eq!(h.core.grant_key_fetches(), fetched);
        // Core failing: a rotation's delivery fails, so it is retried, and the set is kept; a
        // `reloaded` delivery succeeds, so it never fails the other registries' reload.
        h.core.fail_grant_keys(true);
        let delivery =
            kn_nats::testing::config_delivery(MODULE_SIGNING_KEYS, None, Uuid::now_v7(), ConfigChange::Updated);
        assert!(
            dispatcher.deliver(delivery).await.is_err(),
            "a failed rotation refetch is retried"
        );
        dispatcher.deliver(kn_nats::testing::reloaded_delivery()).await.unwrap();
        assert_eq!(h.core.grant_key_fetches(), fetched + 2);
        assert!(matches!(keys.key(new.kid(), INTERVALS).await, KeyLookup::Found(_)));
    }

    /// C20 (4), rule 8: the fetch has the core deadline and a 64 KiB cap; the cache keeps the keys
    /// it has when either fails.
    #[tokio::test]
    async fn fetch_has_a_deadline_and_a_cap() {
        use axum::Router;
        use axum::routing::get;

        let (key, _) = SigningKey::generate().unwrap();
        let set = KeySet::new(vec![key.public_key().clone()]);
        let good = serde_json::to_string(&set.document()).unwrap();
        let mode = Arc::new(std::sync::Mutex::new("good"));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let app = {
            let (mode, seen, good) = (mode.clone(), seen.clone(), good.clone());
            Router::new().route(
                crate::core_client::PRINCIPAL_GRANT_JWKS,
                get(move |headers: axum::http::HeaderMap| {
                    let (mode, seen, good) = (mode.clone(), seen.clone(), good.clone());
                    async move {
                        seen.lock().unwrap().push(
                            headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned),
                        );
                        let current = *mode.lock().unwrap();
                        match current {
                            "slow" => {
                                tokio::time::sleep(Duration::from_secs(30)).await;
                                good
                            }
                            // One byte over the cap, padded inside the JSON document.
                            "large" => format!(
                                "{{\"keys\":[],\"pad\":\"{}\"}}",
                                "x".repeat(kn_jose::jwk::MAX_JWKS_BYTES)
                            ),
                            _ => good,
                        }
                    }
                }),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let url = url::Url::parse(&format!("http://{address}")).unwrap();
        let token = "t".repeat(32);
        let core: Arc<dyn CoreApi> =
            Arc::new(HttpCore::new(url, Secret::new(token.clone()), Duration::from_millis(200)).unwrap());
        let keys = cache(core);
        keys.refresh().await.unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].as_deref(),
            Some(format!("Bearer {token}").as_str()),
            "the internal token"
        );
        assert!(matches!(keys.key(key.kid(), INTERVALS).await, KeyLookup::Found(_)));

        *mode.lock().unwrap() = "slow";
        let started = std::time::Instant::now();
        assert!(keys.refresh().await.is_err(), "the deadline");
        assert!(started.elapsed() < Duration::from_secs(5));

        *mode.lock().unwrap() = "large";
        assert!(keys.refresh().await.is_err(), "the cap");

        // Both failures kept the set.
        assert!(keys.set().unwrap().get(key.kid()).is_some());
        // While the last refresh failed, an unknown kid is unavailable, not unknown.
        assert_eq!(keys.key("unknown", INTERVALS).await, KeyLookup::Unavailable);
    }
}
