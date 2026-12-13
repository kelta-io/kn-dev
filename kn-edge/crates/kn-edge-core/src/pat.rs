//! Personal access tokens at the edge (kn-dev spec p2/01 → Edge; amends spec p1/10 →
//! Credentials → PATs). Pipeline step 10 for a `klt_` token, after tenant resolution:
//!
//! 1. **Shape** `^klt_[A-Za-z0-9]{40}$`, else `401 Invalid or expired token`. The key is the
//!    lower-case hex SHA-256 of the whole token; the token itself is never kept or logged.
//! 2. **Marker** `pat.<sha256>` in `KN_REVOCATIONS`: `401 Token has been revoked`, checked first.
//!    It also evicts every cached entry of that hash ([`Pats::evict_hash`]).
//! 3. **Cache** keyed by `(tenantId, sha256)` ([`TtlCache`]: single flight, bounded). A miss calls
//!    `GET /internal/pats/{tenantId}/{sha256}`; a `404` is cached for
//!    `edge.pat.negative-ttl-seconds` and answers `401 Invalid or expired token`; a failed call is
//!    `503` and never cached.
//! 4. **Expiry** against the cached `expiresAt` on every request: `401 Token has expired`.
//! 5. A token of another tenant is not found in the URL's tenant (C5).
//!
//! The principal, read with the PAT's bound assignment (`orgAssignmentId`, kn-dev spec p9/02
//! R24, R25: refused when it is no longer live or the PAT was created at or before its cutoff),
//! the route check (context `amr` = `pat`) and the assertion (`nid`, `aid` the PAT's binding)
//! follow in the pipeline. Each admitted `(tenantId, sha256)` is recorded; [`Pats::report`] sends them in
//! batches of at most `edge.pat.last-used-max-tokens` to `POST /internal/pats/last-used` every
//! `edge.pat.last-used-window-seconds` (startup's `pat last-used` task). A failed batch is
//! logged, counted and dropped: `lastUsedAt` is informational.
//!
//! Every `reloaded` config delivery (so every NATS reconnect) drops the whole cache.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use aws_lc_rs::digest::{SHA256, digest};
use jiff::Timestamp;
use kn_nats::config::ConfigDelivery;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cache::TtlCache;
use crate::clients::{CallError, CoreApi};
use crate::metrics::metrics;
use crate::settings::{PAT_MAX, PAT_NEGATIVE_TTL, PAT_TTL, Values};

/// The prefix of every personal access token.
pub const TOKEN_PREFIX: &str = "klt_";

/// The number of `[A-Za-z0-9]` characters after [`TOKEN_PREFIX`].
pub const TOKEN_CHARS: usize = 40;

/// `GET /internal/pats/{tenantId}/{sha256}`'s answer (kn-protocol
/// `schemas/internal/pat-lookup.v1.schema.json`). Unknown fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatDoc {
    /// The token's id.
    pub id: Uuid,
    /// The owner.
    pub user_id: Uuid,
    /// When the token stops working.
    pub expires_at: Timestamp,
    /// The assignment the token is bound to (kn-dev spec p9/02 R24): the assertion's `aid`.
    pub org_assignment_id: Uuid,
    /// That assignment's node: the assertion's `nid`.
    pub org_node_id: Uuid,
    /// When the token was minted: refused at or before its assignment's cutoff (R34).
    pub created_at: Timestamp,
}

impl PatDoc {
    /// The binding the token acts as (kn-dev spec p9/02 R24).
    pub fn binding(&self) -> kn_service::assertion::Binding {
        kn_service::assertion::Binding {
            node: self.org_node_id,
            assignment: self.org_assignment_id,
        }
    }
}

/// One admitted token of a last-used report.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedToken {
    /// The URL's tenant.
    pub tenant_id: Uuid,
    /// The token's lower-case hex SHA-256.
    pub sha256: String,
}

/// The body of `POST /internal/pats/last-used`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastUsed {
    /// The window's end.
    pub at: Timestamp,
    /// 1 to `edge.pat.last-used-max-tokens` items.
    pub tokens: Vec<UsedToken>,
}

/// Why a PAT was refused before the principal (`kn_edge_pat_refused_total{reason}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not `klt_` and 40 alphanumerics.
    Shape,
    /// A revocation marker.
    Revoked,
    /// Core does not know it in the URL's tenant (or it is revoked there).
    Unknown,
    /// Past its `expiresAt`.
    Expired,
}

impl Refusal {
    /// The metric label, also the audit reason (prefixed `pat-`).
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::Shape => "shape",
            Refusal::Revoked => "revoked",
            Refusal::Unknown => "unknown",
            Refusal::Expired => "expired",
        }
    }

    /// The audit reason of `kn_edge_auth_refused_total`.
    pub fn audit_reason(self) -> &'static str {
        match self {
            Refusal::Shape => "pat-shape",
            Refusal::Revoked => "pat-revoked",
            Refusal::Unknown => "pat-unknown",
            Refusal::Expired => "pat-expired",
        }
    }
}

/// `true` for `klt_` and exactly 40 ASCII letters and digits.
pub fn is_shape(token: &str) -> bool {
    token.len() == TOKEN_PREFIX.len() + TOKEN_CHARS
        && token.starts_with(TOKEN_PREFIX)
        && token[TOKEN_PREFIX.len()..].bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The lower-case hex SHA-256 of the whole token: the cache key, the lookup path and the marker
/// key's suffix.
pub fn sha256_hex(token: &str) -> String {
    use std::fmt::Write as _;
    let hash = digest(&SHA256, token.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in hash.as_ref() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The PAT cache and the admitted tokens of the running window.
#[derive(Clone)]
pub struct Pats {
    core: Arc<dyn CoreApi>,
    cache: Arc<TtlCache<(Uuid, String), PatDoc, CallError>>,
    used: Arc<Mutex<HashSet<UsedToken>>>,
    claims: Arc<Mutex<HashSet<(Uuid, String)>>>,
}

/// One request's claim on a cold lookup: concurrent requests for the same token join its single
/// flight, so only the claimant spends `pat-ip` (kn-dev spec p2/18 → Refused PATs).
#[derive(Debug)]
pub struct LookupClaim {
    claims: Arc<Mutex<HashSet<(Uuid, String)>>>,
    key: (Uuid, String),
}

impl Drop for LookupClaim {
    fn drop(&mut self) {
        self.claims
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

impl std::fmt::Debug for Pats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pats").field("entries", &self.cache.len()).finish()
    }
}

impl Pats {
    /// An empty cache over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            cache: Arc::new(TtlCache::new()),
            used: Arc::new(Mutex::new(HashSet::new())),
            claims: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// A claim on the lookup of `sha256` in `tenant`; `None` when it is cached or already claimed.
    pub fn claim_lookup(&self, tenant: Uuid, sha256: &str) -> Option<LookupClaim> {
        let key = (tenant, sha256.to_owned());
        if self.cache.contains(&key) {
            return None;
        }
        let mut claims = self.claims.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !claims.insert(key.clone()) {
            return None;
        }
        Some(LookupClaim {
            claims: self.claims.clone(),
            key,
        })
    }

    /// Step 3: the token of `sha256` in `tenant`, from the cache or core. `values` are the
    /// platform values. `Err(NotFound)` is an unknown token, `Err(Unavailable)` a failed call.
    pub async fn lookup(&self, tenant: Uuid, sha256: &str, values: &Values) -> Result<PatDoc, CallError> {
        let ttl = values.seconds(PAT_TTL);
        let negative = values.seconds(PAT_NEGATIVE_TTL);
        let max = usize::try_from(values.u64(PAT_MAX)).unwrap_or(usize::MAX);
        let core = self.core.clone();
        let hash = sha256.to_owned();
        let (answer, hit) = self
            .cache
            .get_or_fetch(
                (tenant, sha256.to_owned()),
                max,
                |answer| match answer {
                    Ok(_) => Some(ttl),
                    Err(CallError::NotFound) => Some(negative),
                    Err(CallError::Unavailable(_)) => None,
                },
                move || Box::pin(async move { core.pat(tenant, &hash).await }),
            )
            .await;
        metrics().pat_lookup(match (&answer, hit) {
            (Ok(_), true) => "hit",
            (Ok(_), false) => "miss",
            (Err(CallError::NotFound), _) => "not_found",
            (Err(CallError::Unavailable(_)), _) => "error",
        });
        if let Err(CallError::Unavailable(problem)) = &answer {
            tracing::warn!(%problem, "PAT lookup failed");
        }
        answer
    }

    /// Step 9: a marker for `sha256` drops every tenant's entry of that hash.
    pub fn evict_hash(&self, sha256: &str) {
        let sha256 = sha256.to_owned();
        self.cache.remove_where(move |(_, hash)| *hash == sha256);
    }

    /// Drops everything.
    pub fn drop_all(&self) {
        self.cache.clear();
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// The config handler: `reloaded` (every NATS reconnect) drops everything.
    pub fn on_config(&self, delivery: &ConfigDelivery) {
        if delivery.is_reloaded() {
            self.drop_all();
        }
    }

    /// Step 8: records an admitted token for the window's report.
    pub fn record_use(&self, tenant: Uuid, sha256: &str) {
        self.used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(UsedToken {
                tenant_id: tenant,
                sha256: sha256.to_owned(),
            });
    }

    /// Sends the window's admitted tokens with `at`, in batches of at most `max`. Returns how
    /// many items were dropped with failed batches.
    pub async fn report(&self, at: Timestamp, max: usize) -> u64 {
        let used: Vec<UsedToken> = std::mem::take(&mut *self.used.lock().unwrap_or_else(PoisonError::into_inner))
            .into_iter()
            .collect();
        let mut dropped = 0u64;
        for chunk in used.chunks(max.max(1)) {
            let report = LastUsed {
                at,
                tokens: chunk.to_vec(),
            };
            if let Err(error) = self.core.pats_last_used(&report).await {
                let items = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
                tracing::warn!(%error, items, "PAT last-used batch dropped");
                metrics().pat_last_used_dropped(items);
                dropped += items;
            }
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use jiff::SignedDuration;
    use serde_json::Value;

    use super::*;
    use crate::assertion::AMR_PAT;
    use crate::pipeline::{Decision, Phase, RequestHead};
    use crate::settings::{self as edge_settings, INTERNAL_CALL_TIMEOUT};
    use crate::testing::{self, EdgeBuilder, FakeCore};

    fn values() -> Values {
        testing::values_with(&[])
    }

    fn in_hours(hours: i64) -> Timestamp {
        Timestamp::now() + SignedDuration::from_hours(hours)
    }

    #[test]
    fn shape_and_hash() {
        let token = format!("klt_{}", "aB3".repeat(13) + "x");
        assert!(is_shape(&token));
        for bad in [
            "klt_short".to_owned(),
            format!("klt_{}", "a".repeat(41)),
            format!("klt_{}-", "a".repeat(39)),
            format!("kl__{}", "a".repeat(40)),
            format!("klt_{}é", "a".repeat(38)),
        ] {
            assert!(!is_shape(&bad), "{bad}");
        }
        // SHA-256("abc").
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn cache_is_keyed_by_tenant_and_hash() {
        let core = Arc::new(FakeCore::default());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (_, hash, doc) = core.add_pat(a, Uuid::now_v7(), in_hours(1));
        let pats = Pats::new(core.clone());
        assert_eq!(pats.lookup(a, &hash, &values()).await, Ok(doc.clone()));
        assert_eq!(pats.lookup(a, &hash, &values()).await, Ok(doc));
        assert_eq!(core.pat_calls(), 1, "the second read is a hit");
        // The same hash under another tenant is its own entry, and not found there.
        assert_eq!(pats.lookup(b, &hash, &values()).await, Err(CallError::NotFound));
        assert_eq!(core.pat_calls(), 2);
        assert_eq!(pats.lookup(b, &hash, &values()).await, Err(CallError::NotFound));
        assert_eq!(core.pat_calls(), 2, "a 404 is cached");
        assert_eq!(pats.len(), 2);
    }

    #[tokio::test]
    async fn marker_evicts_every_tenant_entry() {
        let core = Arc::new(FakeCore::default());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (_, hash, _) = core.add_pat(a, Uuid::now_v7(), in_hours(1));
        let (_, other, _) = core.add_pat(a, Uuid::now_v7(), in_hours(1));
        let pats = Pats::new(core.clone());
        pats.lookup(a, &hash, &values()).await.unwrap();
        pats.lookup(b, &hash, &values()).await.unwrap_err();
        pats.lookup(a, &other, &values()).await.unwrap();
        assert_eq!(pats.len(), 3);
        pats.evict_hash(&hash);
        assert_eq!(pats.len(), 1, "only the other hash stays");
        pats.lookup(a, &hash, &values()).await.unwrap();
        assert_eq!(core.pat_calls(), 4, "an evicted entry is read again");
    }

    /// D6: a marker outlives every cached entry: the longest cache lifetime plus the longest
    /// lookup stays below `KN_REVOCATIONS`'s `max_age`.
    #[test]
    fn cache_ttl_bound_is_below_the_bucket_age() {
        let maximum = |key: &str| {
            edge_settings::definitions()
                .into_iter()
                .find(|d| d.key == key)
                .and_then(|d| d.schema.get("maximum").and_then(Value::as_u64))
                .unwrap()
        };
        let ttl = Duration::from_secs(maximum(PAT_TTL));
        let call = Duration::from_millis(maximum(INTERNAL_CALL_TIMEOUT));
        assert!(ttl + call < kn_nats::buckets::KN_REVOCATIONS.max_age);
    }

    #[tokio::test]
    async fn last_used_batches_respect_the_max() {
        let core = Arc::new(FakeCore::default());
        let pats = Pats::new(core.clone());
        let tenant = Uuid::now_v7();
        for i in 0..25 {
            pats.record_use(tenant, &sha256_hex(&i.to_string()));
        }
        // The same token twice in a window is one item.
        pats.record_use(tenant, &sha256_hex("0"));
        let at = Timestamp::now();
        assert_eq!(pats.report(at, 10).await, 0);
        let reports = core.last_used_reports();
        let sizes: Vec<usize> = reports.iter().map(|r| r.tokens.len()).collect();
        assert_eq!(sizes, [10, 10, 5]);
        assert!(reports.iter().all(|r| r.at == at));
        // The window is empty afterwards.
        assert_eq!(pats.report(at, 10).await, 0);
        assert_eq!(core.last_used_reports().len(), 3);
        // A failed batch is dropped and counted.
        pats.record_use(tenant, &sha256_hex("x"));
        core.fail_endpoint("pats-last-used", true);
        assert_eq!(pats.report(at, 10).await, 1);
        core.fail_endpoint("pats-last-used", false);
        assert_eq!(pats.report(at, 10).await, 0);
        assert_eq!(core.last_used_reports().len(), 3, "a dropped batch is not resent");
    }

    // The pipeline (step 10 for a PAT).

    fn reply(decision: Decision) -> (u16, Value) {
        match decision {
            Decision::Reply(reply) => (
                reply.status.as_u16(),
                serde_json::from_slice(&reply.body).unwrap_or(Value::Null),
            ),
            other => panic!("not a reply: {other:?}"),
        }
    }

    fn with_pat(target: &str, token: &str) -> RequestHead {
        let authorization = format!("Bearer {token}");
        testing::head("GET", target, &[("authorization", authorization.as_str())])
    }

    fn assertion_claims(decision: &Decision) -> Value {
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        let mut headers = http::HeaderMap::new();
        plan.apply_request_headers(&mut headers);
        let assertion = headers.get("kn-assertion").unwrap().to_str().unwrap();
        let payload = assertion.split('.').nth(1).unwrap();
        use base64::Engine as _;
        serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap()
    }

    /// Kn-dev spec p9/02 R24: the lookup's `orgAssignmentId`, `orgNodeId` and `createdAt` are
    /// read; the principal is read with the PAT's assignment and the assertion signs its node and
    /// assignment as `nid` and `aid`. A non-root PAT passes the interim list only (R28), and a PAT
    /// whose assignment is no longer the owner's is revoked (R25).
    #[tokio::test]
    async fn lookup_carries_the_binding() {
        let document = serde_json::json!({
            "id": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901",
            "userId": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001",
            "expiresAt": "2027-02-01T00:00:00Z",
            "orgAssignmentId": "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a01",
            "orgNodeId": "019a3d6e-0000-7c3a-9b1e-4d2f8a6c0001",
            "createdAt": "2026-11-01T00:00:00Z"
        });
        let doc: PatDoc = serde_json::from_value(document.clone()).unwrap();
        assert_eq!(doc.binding().assignment.to_string(), document["orgAssignmentId"]);
        assert_eq!(doc.binding().node.to_string(), document["orgNodeId"]);
        assert_eq!(doc.created_at.to_string(), "2026-11-01T00:00:00Z");
        for member in ["orgAssignmentId", "orgNodeId", "createdAt"] {
            let mut without = document.clone();
            without.as_object_mut().unwrap().remove(member);
            assert!(
                serde_json::from_value::<PatDoc>(without).is_err(),
                "{member} is required"
            );
        }

        let builder = EdgeBuilder::new();
        let (tenant, user) = (builder.tenant, builder.user);
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(user, node);
        let (_, _, mut doc) = builder.core.add_pat(tenant, user, in_hours(1));
        doc.org_assignment_id = assignment;
        doc.org_node_id = node;
        let (token, _, _) = builder.core.add_pat_doc(tenant, doc);
        let edge = builder.build_loaded().await;
        let decision = edge.decide(&with_pat("/acme/api/me", &token), Phase::Ready).await;
        let claims = assertion_claims(&decision);
        assert_eq!(claims["nid"], node.to_string());
        assert_eq!(claims["aid"], assignment.to_string());
        assert_eq!(builder.core.principal_assignments(), [Some(assignment)]);
        // A `root-only` operation (a collection's `_history`, kn-dev spec p9/05 R13), the non-root
        // PAT is refused before the route check.
        let (status, body) = reply(
            edge.decide(&with_pat("/acme/api/users/_history", &token), Phase::Ready)
                .await,
        );
        assert_eq!(
            (status, body["errors"][0]["code"].as_str()),
            (403, Some("ORG_NODE_NOT_ENFORCED"))
        );
        // Its assignment removed: revoked.
        builder.core.change_assignment(assignment, |a| a.id = Uuid::now_v7());
        edge.principals().drop_user(user);
        let (status, body) = reply(edge.decide(&with_pat("/acme/api/me", &token), Phase::Ready).await);
        assert_eq!(
            (status, body["errors"][0]["detail"].as_str()),
            (401, Some("Token has been revoked"))
        );
    }

    /// R13: a PAT reaches core as its owner, `amr` `pat`; its use is recorded.
    #[tokio::test]
    async fn a_pat_reaches_core_as_its_owner() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (tenant, user) = (builder.tenant, builder.user);
        let (token, hash, _) = builder.core.add_pat(tenant, user, in_hours(1));
        let decision = edge.decide(&with_pat("/acme/api/users", &token), Phase::Ready).await;
        let claims = assertion_claims(&decision);
        assert_eq!(claims["sub"], user.to_string());
        assert_eq!(claims["amr"], AMR_PAT);
        assert_eq!(claims["tid"], tenant.to_string());
        assert!(claims.get("cjti").is_none());
        edge.pats().report(Timestamp::now(), 10).await;
        let reports = builder.core.last_used_reports();
        assert_eq!(
            reports[0].tokens,
            [UsedToken {
                tenant_id: tenant,
                sha256: hash
            }]
        );
    }

    /// R9, R15, C5: the refusals and their details.
    #[tokio::test]
    async fn refusals() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (tenant, user) = (builder.tenant, builder.user);
        let (expired, _, _) = builder.core.add_pat(tenant, user, in_hours(-1));
        let (revoked, revoked_hash, _) = builder.core.add_pat(tenant, user, in_hours(1));
        let other_tenant = builder.core.add_tenant("other", "ACTIVE");
        let (foreign, _, _) = builder.core.add_pat(other_tenant, Uuid::now_v7(), in_hours(1));
        let unknown = format!("klt_{}", "Z".repeat(40));
        let now = kn_revocation::now_ms();
        let marker = serde_json::to_vec(&kn_revocation::Marker {
            revoked_at_ms: now,
            expires_at_ms: now + 600_000,
        })
        .unwrap();
        edge.revocations().view().apply(
            &kn_revocation::pat_key(&revoked_hash),
            async_nats::jetstream::kv::Operation::Put,
            &marker,
            1,
            now,
        );
        for (token, detail) in [
            ("klt_short".to_owned(), "Invalid or expired token"),
            (unknown, "Invalid or expired token"),
            (foreign, "Invalid or expired token"),
            (expired, "Token has expired"),
            (revoked, "Token has been revoked"),
        ] {
            let (status, body) = reply(edge.decide(&with_pat("/acme/api/users", &token), Phase::Ready).await);
            assert_eq!(status, 401, "{body}");
            assert_eq!(body["errors"][0]["detail"], detail, "{body}");
        }
        // The unknown and foreign hashes are cached as not found, the expired one as found; the
        // revoked hash never reached the cache.
        assert_eq!(edge.pats().len(), 3);
    }

    /// C15: a failed lookup is `503` and the next request asks again.
    #[tokio::test]
    async fn failed_lookup_is_503_and_not_cached() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (token, _, _) = builder.core.add_pat(builder.tenant, builder.user, in_hours(1));
        builder.core.fail_endpoint("pats", true);
        let (status, body) = reply(edge.decide(&with_pat("/acme/api/users", &token), Phase::Ready).await);
        assert_eq!(status, 503, "{body}");
        assert_eq!(body["errors"][0]["code"], "SERVICE_UNAVAILABLE");
        assert!(edge.pats().is_empty());
        builder.core.fail_endpoint("pats", false);
        let decision = edge.decide(&with_pat("/acme/api/users", &token), Phase::Ready).await;
        assert!(matches!(decision, Decision::Forward(_)), "{decision:?}");
        assert_eq!(builder.core.pat_calls(), 2);
    }

    /// C2: a credential-issuance route refuses a PAT (`403 Access denied`); an access token
    /// passes.
    #[tokio::test]
    async fn a_credential_issuance_route_refuses_a_pat() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (token, _, _) = builder.core.add_pat(builder.tenant, builder.user, in_hours(1));
        let authorization = format!("Bearer {token}");
        let mint = testing::head(
            "POST",
            "/acme/api/me/tokens",
            &[("authorization", authorization.as_str())],
        );
        let (status, body) = reply(edge.decide(&mint, Phase::Ready).await);
        assert_eq!(
            (status, body["errors"][0]["detail"].as_str()),
            (403, Some("Access denied"))
        );
        let list = with_pat("/acme/api/me/tokens", &token);
        assert!(matches!(edge.decide(&list, Phase::Ready).await, Decision::Forward(_)));
        let oidc = testing::authorized(&builder, "POST", "/acme/api/me/tokens", &[]);
        assert!(matches!(edge.decide(&oidc, Phase::Ready).await, Decision::Forward(_)));
    }

    /// A deactivated owner: the principal check answers `401 User is not active`.
    #[tokio::test]
    async fn an_inactive_owner_is_401() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let tenant = builder.tenant;
        let user = builder.core.add_principal(tenant, "INACTIVE", &["API_ACCESS"]);
        let (token, _, _) = builder.core.add_pat(tenant, user, in_hours(1));
        let (status, body) = reply(edge.decide(&with_pat("/acme/api/users", &token), Phase::Ready).await);
        assert_eq!(
            (status, body["errors"][0]["detail"].as_str()),
            (401, Some("User is not active"))
        );
    }

    /// A `ws` route still takes access tokens only (kn-dev spec p2/02 E3).
    #[tokio::test]
    async fn a_ws_route_refuses_a_pat() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let (token, _, _) = builder.core.add_pat(builder.tenant, builder.user, in_hours(1));
        let authorization = format!("Bearer {token}");
        let head = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[
                ("authorization", authorization.as_str()),
                ("connection", "Upgrade"),
                ("upgrade", "websocket"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ],
        );
        let (status, _) = reply(edge.decide(&head, Phase::Ready).await);
        assert_eq!(status, 401);
        assert_eq!(builder.core.pat_calls(), 0);
    }
}
