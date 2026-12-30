//! Guest admission's budgets (kn-dev spec p2/25 → Edge admission, Budget, C23).
//!
//! A request with no credential on a `guest` route passes the tenant snapshot's gate
//! ([`crate::tenant_policies::TenantPolicies::guest_gate`]) and then the budgets here, in
//! `Edge::admit_guest`. The daily budgets are read strictly, as spec 18's limits are: effectively
//! `null` closes guests (`401`), and unknown is never treated as a value (`503`). Past them, the
//! in-flight cap and one [`GuestLedger`] debit.
//!
//! Production debits through spec 18's ledger ([`crate::admission::LedgerGuests`]). [`NoLedger`]
//! is the seam's closed default: a finite budget answers `503`, so no guest is admitted without a
//! debit.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_rate::GuestPolicy;
use serde_json::Value;
use uuid::Uuid;

use crate::admission::{Denial, TenantRequest};
use crate::settings::Values;

/// `quota.guest-api-calls-per-day`: debited per admitted guest request.
pub const CALLS_PER_DAY: &str = "quota.guest-api-calls-per-day";
/// `quota.guest-records-per-day`: debited per guest create attempt.
pub const RECORDS_PER_DAY: &str = "quota.guest-records-per-day";
/// `quota.guest-max-concurrent`: in-flight guest requests, per tenant, per process.
pub const MAX_CONCURRENT: &str = "quota.guest-max-concurrent";

/// The fixed `User` entity id of a guest. It is never a UUID, so it matches no user.
pub const ENTITY_ID: &str = "guest";
/// A guest's `userType`.
pub const USER_TYPE: &str = "GUEST";
/// A guest's `context.amr`.
pub const AMR: &str = "none";

/// A daily guest budget as the tenant's settings hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Budget {
    /// Effectively `null`: guests stay closed, so a grant alone is `401`.
    Off,
    /// A finite daily limit; `0` is a limit of zero.
    Limit(u64),
    /// A key missing from the registry, or a value outside its schema.
    Unknown,
}

/// The strict read of `key`. It never takes the ordinary reader's compiled default, which would
/// turn a damaged value into another value (spec 18 → Unknown is not unlimited).
pub fn budget(values: &Values, key: &str) -> Budget {
    let view = values.view();
    let Ok(effective) = view.effective(key) else {
        return Budget::Unknown;
    };
    if effective.value.is_null() {
        return Budget::Off;
    }
    let Some(limit) = effective.value.as_u64() else {
        return Budget::Unknown;
    };
    let bound = |name: &str| {
        view.definition(key)
            .and_then(|definition| definition.schema.get(name))
            .and_then(Value::as_u64)
    };
    if bound("minimum").is_some_and(|minimum| limit < minimum)
        || bound("maximum").is_some_and(|maximum| limit > maximum)
    {
        return Budget::Unknown;
    }
    Budget::Limit(limit)
}

/// `quota.guest-max-concurrent` of this tenant, strictly: a value outside its schema is unknown
/// (spec 18 → `unknown_guest_max_concurrent_or_burst_is_503`), and `null` or `0` never opens.
pub fn max_concurrent(values: &Values) -> Option<u64> {
    let view = values.view();
    let effective = view.effective(MAX_CONCURRENT).ok()?;
    effective.value.as_u64().filter(|cap| (1..=1024).contains(cap))
}

/// One admitted guest request, for the ledger to debit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestDebit {
    /// The tenant.
    pub tenant: Uuid,
    /// `quota.guest-api-calls-per-day`.
    pub calls_per_day: u64,
    /// `quota.guest-records-per-day`.
    pub records_per_day: u64,
    /// A create attempt, which also spends the record budget: a failed attempt spends it too.
    pub create: bool,
    /// The tenant's guest policy as this view reads it.
    pub policy: GuestPolicy,
    /// The request, for the ledger's call.
    pub request: TenantRequest,
}

/// What the ledger answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerAnswer {
    /// Every budget this request spends was debited: forward it.
    Debited,
    /// Proven exhaustion: `429`, reporting the denying key.
    Spent(Denial),
    /// Unavailable or ambiguous: `503`.
    Unavailable,
}

/// **Spec 18's seam.** The durable guest debit, inside 18's admission RPCs. A guest is forwarded
/// only on [`LedgerAnswer::Debited`]. An implementation bounds its own remote call (rule 8) and
/// answers [`LedgerAnswer::Unavailable`] when it cannot decide.
pub trait GuestLedger: Send + Sync {
    /// Debits one admitted guest request, at admission: 18 has no response-time write.
    fn debit(&self, debit: GuestDebit) -> BoxFuture<'_, LedgerAnswer>;
}

/// The production ledger until spec 18 lands: it debits nothing, so it admits nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoLedger;

impl GuestLedger for NoLedger {
    fn debit(&self, _debit: GuestDebit) -> BoxFuture<'_, LedgerAnswer> {
        async { LedgerAnswer::Unavailable }.boxed()
    }
}

/// The in-flight guest requests of this process, per tenant.
#[derive(Clone, Debug, Default)]
pub struct GuestSlots {
    in_flight: Arc<Mutex<HashMap<Uuid, u64>>>,
}

impl GuestSlots {
    /// A slot of `tenant`, or `None` at `cap`.
    pub fn acquire(&self, tenant: Uuid, cap: u64) -> Option<GuestSlot> {
        let mut in_flight = self.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        let count = in_flight.entry(tenant).or_insert(0);
        if *count >= cap {
            if *count == 0 {
                in_flight.remove(&tenant);
            }
            return None;
        }
        *count += 1;
        Some(GuestSlot {
            slots: self.clone(),
            tenant,
        })
    }

    /// `tenant`'s in-flight guest requests.
    pub fn in_flight(&self, tenant: Uuid) -> u64 {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&tenant)
            .copied()
            .unwrap_or(0)
    }
}

/// One in-flight guest request; dropping it frees the slot.
#[derive(Debug)]
pub struct GuestSlot {
    slots: GuestSlots,
    tenant: Uuid,
}

impl Drop for GuestSlot {
    fn drop(&mut self) {
        let mut in_flight = self.slots.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = in_flight.get_mut(&self.tenant) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                in_flight.remove(&self.tenant);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::{BTreeMap, BTreeSet};
    use std::time::{Duration, Instant};

    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use http::StatusCode;
    use http::header::RETRY_AFTER;
    use serde_json::{Value, json};

    use super::*;
    use crate::pipeline::{Decision, Edge, ForwardPlan, Phase, Reply};
    use crate::tenant_policies::{GuestDoc, GuestGate, TenantPolicyDoc, test_document};
    use crate::testing::{self, EdgeBuilder, RateReply};
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::config_delivery;
    use kn_rate::wire::Admission;

    const TARGET: &str = "/acme/api/orders";
    const MISSING: &str = "Missing Authorization header";

    struct Fixture {
        builder: EdgeBuilder,
        edge: Edge,
        guest_profile: Uuid,
        member_profile: Uuid,
    }

    /// `core.api` as the `guest` row it becomes once spec 18 lands, under core's real owner.
    fn guest_routes() -> Value {
        let mut feed = testing::route_feed(2);
        let routes = feed["routes"].as_array_mut().unwrap();
        let api = routes.iter_mut().find(|route| route["id"] == "core.api").unwrap();
        api["owner"] = json!("core");
        api["auth"] = json!("guest");
        feed
    }

    impl Fixture {
        /// `acme` with this `guest` fact, finite budgets unless a test changes them.
        async fn new(enabled: bool) -> Self {
            Self::with(EdgeBuilder::new(), enabled).await
        }

        /// Guests open, debiting through spec 18's real admission client over the fake ledger,
        /// with an installed authority and a context.
        async fn through_admission() -> Self {
            let builder = EdgeBuilder::new().guest_through_admission();
            builder
                .layers
                .set_platform_value(kn_rate::policy::AUTHORITY_INSTALLED, json!(true));
            let fixture = Self::with(builder, true).await;
            fixture.edge.admission().tick().await;
            assert!(fixture.edge.admission().has_context());
            fixture
        }

        async fn with(builder: EdgeBuilder, enabled: bool) -> Self {
            let member_profile = builder
                .core
                .bound_principal(builder.tenant, builder.user)
                .await
                .unwrap()
                .profile_id
                .unwrap();
            builder.layers.define_guest_budgets();
            builder
                .layers
                .set_tenant_value(builder.tenant, CALLS_PER_DAY, json!(100));
            builder
                .layers
                .set_tenant_value(builder.tenant, RECORDS_PER_DAY, json!(10));
            builder.core.set_routes(guest_routes());
            let guest_profile = Uuid::now_v7();
            let mut fixture = Self {
                edge: builder.build(),
                builder,
                guest_profile,
                member_profile,
            };
            let doc = fixture.document(1, enabled);
            fixture
                .builder
                .core
                .set_tenant_policy_document(fixture.builder.tenant, doc);
            fixture.edge = fixture.builder.build_loaded().await;
            fixture.warm().await;
            fixture
        }

        /// Loads the tenant's settings view, as a member's first request would: an anonymous
        /// request never waits on a cold one.
        async fn warm(&self) {
            let tenant = kn_db::TenantId::from_uuid(self.builder.tenant).unwrap();
            self.edge.settings().tenant(tenant).await.unwrap();
        }

        fn document(&self, generation: u64, enabled: bool) -> TenantPolicyDoc {
            let names: BTreeSet<String> = BTreeSet::from(["API_ACCESS".to_owned()]);
            let mut doc = test_document(
                self.builder.tenant,
                generation,
                BTreeMap::from([(self.member_profile, names.clone()), (self.guest_profile, names)]),
            );
            doc.guest = Some(GuestDoc {
                enabled,
                profile_id: self.guest_profile,
            });
            doc
        }

        async fn decide(&self, method: &str) -> Decision {
            self.edge
                .decide(&testing::head(method, TARGET, &[]), Phase::Ready)
                .await
        }

        async fn reply(&self) -> Reply {
            reply(self.decide("GET").await)
        }

        async fn plan(&self, method: &str) -> ForwardPlan {
            match self.decide(method).await {
                Decision::Forward(plan) => *plan,
                other => panic!("not forwarded: {other:?}"),
            }
        }

        fn budget_value(&self, key: &str, value: Value) {
            self.builder.layers.set_tenant_value(self.builder.tenant, key, value);
        }

        /// Settings changed: a new edge reads them from the fake.
        async fn rebuilt(mut self) -> Self {
            self.edge = self.builder.build_loaded().await;
            self.warm().await;
            self
        }
    }

    fn reply(decision: Decision) -> Reply {
        match decision {
            Decision::Reply(reply) => reply,
            other => panic!("not a reply: {other:?}"),
        }
    }

    fn detail(reply: &Reply) -> String {
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        body["errors"][0]["detail"].as_str().unwrap().to_owned()
    }

    fn code(reply: &Reply) -> String {
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        body["errors"][0]["code"].as_str().unwrap().to_owned()
    }

    fn assert_missing(reply: &Reply) {
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_eq!(detail(reply), MISSING);
    }

    fn assert_retry_503(reply: &Reply, expected: &str) {
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(code(reply), expected);
        assert_eq!(reply.headers[RETRY_AFTER], "1");
    }

    fn assertion_claims(plan: &ForwardPlan) -> Value {
        let assertion = plan.set[kn_service::assertion::HEADER].to_str().unwrap();
        let payload = assertion.split('.').nth(1).unwrap();
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn an_admitted_guest_is_forwarded_with_a_tid_only_assertion_after_one_debit() {
        let fixture = Fixture::new(true).await;
        let plan = fixture.plan("GET").await;
        let claims = assertion_claims(&plan);
        assert_eq!(claims["tid"], fixture.builder.tenant.to_string());
        assert!(claims.get("sub").is_none() && claims.get("amr").is_none(), "{claims}");
        let debits = fixture.builder.ledger.debits();
        assert_eq!(debits.len(), 1);
        assert_eq!(debits[0].tenant, fixture.builder.tenant);
        assert_eq!((debits[0].calls_per_day, debits[0].records_per_day), (100, 10));
        assert!(!debits[0].create);
        let _create = fixture.plan("POST").await;
        assert!(fixture.builder.ledger.debits()[1].create, "a POST is a create attempt");
    }

    async fn media_fixture(enabled: bool) -> Fixture {
        with_media_routes(Fixture::new(enabled).await).await
    }

    async fn with_media_routes(mut fixture: Fixture) -> Fixture {
        let mut feed = guest_routes();
        let routes = feed["routes"].as_array_mut().unwrap();
        for (key, method, path, cap) in [
            ("public-media-uploads", "POST", "/public-media-uploads", 16384),
            (
                "public-media-completions",
                "POST",
                "/public-media-uploads/*/completions",
                2048,
            ),
            ("public-media-list", "GET", "/public-media", 1024),
            ("public-media-content", "GET", "/public-media/*/content", 1024),
        ] {
            routes.push(json!({
                "id": format!("module.kn-files.{key}"), "owner": "module:kn-files", "base": "root",
                "tenant": true, "path": format!("/modules/kn-files{path}"), "methods": [method],
                "target": {"service": "kn-core"}, "auth": "public", "guestMedia": true,
                "maxBodyBytes": cap, "responseHeaders": if key == "public-media-content" { "module-public-media" } else { "module" },
                "timeouts": if key == "public-media-content" { json!({"idleMs": 1000}) } else { json!({}) }
            }));
        }
        fixture.builder.core.set_routes(feed);
        fixture.edge = fixture.builder.build_loaded().await;
        fixture.warm().await;
        fixture
    }

    #[tokio::test]
    async fn native_media_admits_anonymous_even_with_a_credential_and_debits_only_one_create() {
        let fixture = media_fixture(true).await;
        for (method, path, operation) in [
            ("POST", "/public-media-uploads", "intake"),
            ("POST", "/public-media-uploads/id/completions", "completion"),
            ("GET", "/public-media?catalogKey=some-key", "list"),
            ("GET", "/public-media/id/content", "content"),
        ] {
            let target = format!("/acme/modules/kn-files{path}");
            let head = testing::authorized(&fixture.builder, method, &target, &[]);
            let Decision::Forward(plan) = fixture.edge.decide(&head, Phase::Ready).await else {
                panic!("media operation was not forwarded: {operation}");
            };
            let claims = assertion_claims(&plan);
            assert_eq!(claims["guestMediaAdmission"], operation);
            assert!(claims.get("sub").is_none());
            assert_eq!(claims["htu"], target);
            assert!(plan.remove.contains(&http::header::AUTHORIZATION));
            if operation == "content" {
                let mut headers = http::HeaderMap::new();
                for (name, value) in [
                    ("set-cookie", "private=value"),
                    ("access-control-allow-origin", "*"),
                    ("access-control-allow-credentials", "true"),
                    ("cache-control", "public"),
                ] {
                    headers.insert(
                        http::HeaderName::from_static(name),
                        http::HeaderValue::from_static(value),
                    );
                }
                plan.response.apply(&mut headers);
                assert_eq!(headers["cross-origin-resource-policy"], "cross-origin");
                assert_eq!(headers["cache-control"], "no-store");
                assert_eq!(headers["x-content-type-options"], "nosniff");
                assert!(!headers.contains_key("set-cookie"));
                assert!(!headers.contains_key("access-control-allow-origin"));
                assert!(!headers.contains_key("access-control-allow-credentials"));
            }
        }
        let debits = fixture.builder.ledger.debits();
        assert_eq!(debits.len(), 4);
        assert_eq!(
            debits.iter().map(|debit| debit.create).collect::<Vec<_>>(),
            vec![true, false, false, false]
        );
    }

    #[tokio::test]
    async fn native_media_completion_does_not_spend_or_hit_the_record_budget_memo() {
        let fixture = with_media_routes(Fixture::through_admission().await).await;
        fixture.edge.admission().tick().await;
        fixture.builder.core.rate_reply(RateReply::Deny {
            key: kn_rate::wire::LimitingKey::GuestRecords,
            burst: 0,
            retry_after_ms: None,
        });
        let intake = testing::head("POST", "/acme/modules/kn-files/public-media-uploads", &[]);
        let completion = testing::head(
            "POST",
            "/acme/modules/kn-files/public-media-uploads/id/completions",
            &[],
        );
        let refused = reply(fixture.edge.decide(&intake, Phase::Ready).await);
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(matches!(
            fixture.edge.decide(&completion, Phase::Ready).await,
            Decision::Forward(_)
        ));
        assert_eq!(guest_admits(&fixture), 2);
        assert_eq!(
            reply(fixture.edge.decide(&intake, Phase::Ready).await).status,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            guest_admits(&fixture),
            2,
            "the exhausted record budget still closes intake"
        );
    }

    #[tokio::test]
    async fn disabled_guest_media_is_404_without_a_debit_and_closed_snapshot_is_503() {
        let fixture = media_fixture(false).await;
        let head = testing::head("GET", "/acme/modules/kn-files/public-media", &[]);
        let refused = reply(fixture.edge.decide(&head, Phase::Ready).await);
        assert_eq!(refused.status, StatusCode::NOT_FOUND);
        assert!(fixture.builder.ledger.debits().is_empty());
        fixture.edge.tenant_policies().follower_lost();
        let refused = reply(fixture.edge.decide(&head, Phase::Ready).await);
        assert_retry_503(&refused, "SERVICE_UNAVAILABLE");
        assert!(fixture.builder.ledger.debits().is_empty());
    }

    #[tokio::test]
    async fn closed_snapshot_after_enabled_is_503_with_no_wait() {
        let fixture = Fixture::new(true).await;
        let policies = fixture.edge.tenant_policies();
        let tenant = fixture.builder.tenant;
        let reloads = fixture.builder.core.tenant_policy_calls();
        // Every way a snapshot closes: behind a revision, a lost follower, a lost transport.
        let closes: [&dyn Fn(); 3] = [
            &|| policies.invalidate(tenant, 9).unwrap(),
            &|| policies.follower_lost(),
            &|| policies.set_test_connected(false),
        ];
        for close in closes {
            close();
            // The p2/14 wait is seconds by default; this must not take it.
            let started = Instant::now();
            let answer = fixture.reply().await;
            assert!(
                started.elapsed() < Duration::from_millis(500),
                "{:?}",
                started.elapsed()
            );
            assert_retry_503(&answer, "SERVICE_UNAVAILABLE");
        }
        assert_eq!(
            fixture.builder.core.tenant_policy_calls(),
            reloads,
            "a guest fetches nothing"
        );
        assert_eq!(fixture.builder.core.authz_head_calls(), 0);
        assert!(fixture.builder.ledger.debits().is_empty());
    }

    #[tokio::test]
    async fn closed_snapshot_with_no_guests_is_401() {
        let fixture = Fixture::new(false).await;
        fixture
            .edge
            .tenant_policies()
            .invalidate(fixture.builder.tenant, 9)
            .unwrap();
        assert_missing(&fixture.reply().await);

        // No last-known value at all: a tenant the follower never loaded.
        let unseen = fixture.builder.core.add_tenant("unseen", "ACTIVE");
        fixture.edge.tenants().load().await.unwrap();
        let answer = reply(
            fixture
                .edge
                .decide(&testing::head("GET", "/unseen/api/orders", &[]), Phase::Ready)
                .await,
        );
        assert_missing(&answer);
        assert_eq!(fixture.edge.tenant_policies().version(unseen), None);
        assert_eq!(fixture.builder.core.authz_head_calls(), 0);
    }

    #[tokio::test]
    async fn last_known_guests_follow_the_published_document_across_a_closure() {
        let fixture = Fixture::new(true).await;
        let tenant = fixture.builder.tenant;
        let policies = fixture.edge.tenant_policies();
        fixture
            .builder
            .core
            .set_tenant_policy_document(tenant, fixture.document(2, false));
        policies.invalidate(tenant, 2).unwrap();
        assert_retry_503(&fixture.reply().await, "SERVICE_UNAVAILABLE");
        policies.reload(tenant).await.unwrap();
        policies.invalidate(tenant, 3).unwrap();
        assert_missing(&fixture.reply().await);
    }

    #[tokio::test]
    async fn disabled_is_401_with_no_head_call() {
        let fixture = Fixture::new(false).await;
        // A head ahead of the snapshot: a member's deny would ask, a guest's never does.
        fixture.builder.core.set_authz_head(fixture.builder.tenant, 9);
        assert_missing(&fixture.reply().await);
        assert_eq!(fixture.builder.core.authz_head_calls(), 0);
    }

    #[tokio::test]
    async fn bad_credential_on_guest_route_is_401() {
        let fixture = Fixture::new(true).await;
        for header in ["Bearer not-a-token", "Basic Zm9vOmJhcg==", ""] {
            let head = testing::head("GET", TARGET, &[("authorization", header)]);
            let answer = reply(fixture.edge.decide(&head, Phase::Ready).await);
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{header}");
            assert_ne!(detail(&answer), MISSING, "{header}");
        }
        assert!(fixture.builder.ledger.debits().is_empty(), "never a guest");
    }

    #[tokio::test]
    async fn a_good_credential_on_a_guest_route_is_the_user_and_spends_no_guest_budget() {
        let fixture = Fixture::new(true).await;
        let head = testing::authorized(&fixture.builder, "GET", TARGET, &[]);
        let Decision::Forward(plan) = fixture.edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        assert_eq!(assertion_claims(&plan)["sub"], fixture.builder.user.to_string());
        assert!(fixture.builder.ledger.debits().is_empty());
        assert_eq!(fixture.edge.guest_slots().in_flight(fixture.builder.tenant), 0);
        assert_eq!(fixture.edge.api_calls().pending(), 1);
    }

    #[tokio::test]
    async fn guest_not_admin_refuses_an_admin_route() {
        let fixture = Fixture::new(true).await;
        let mut route = testing::route("synthetic.guest", "/api/synthetic/**");
        route.auth = kn_routes::Auth::Guest;
        let gate = |route: &kn_routes::Route| {
            fixture
                .edge
                .tenant_policies()
                .guest_gate(fixture.edge.policies(), route, fixture.builder.tenant)
        };
        assert_eq!(gate(&route), GuestGate::Admit);
        // The validator keeps this row out of a route table; the policy is the second line.
        route.tags = vec!["admin".to_owned()];
        assert_eq!(gate(&route), GuestGate::Refuse);
    }

    #[tokio::test]
    async fn a_route_the_guest_profile_cannot_hold_is_401() {
        let fixture = Fixture::new(true).await;
        let mut route = testing::route("synthetic.guest", "/api/synthetic/**");
        route.permission = Some("SYNTHETIC_ROUTE".to_owned());
        assert_eq!(
            fixture
                .edge
                .tenant_policies()
                .guest_gate(fixture.edge.policies(), &route, fixture.builder.tenant),
            GuestGate::Refuse
        );
    }

    #[tokio::test]
    async fn a_closed_platform_set_is_503_for_a_tenant_with_guests() {
        let fixture = Fixture::new(true).await;
        fixture.edge.policies().invalidate();
        assert_retry_503(&fixture.reply().await, "SERVICE_UNAVAILABLE");
    }

    #[tokio::test]
    async fn old_policy_document_without_guest_loads() {
        let fixture = Fixture::new(true).await;
        let tenant = fixture.builder.tenant;
        let mut old = serde_json::to_value(fixture.document(2, true)).unwrap();
        old.as_object_mut().unwrap().remove("guest");
        let old: TenantPolicyDoc = serde_json::from_value(old).unwrap();
        assert_eq!(old.guest, None);
        fixture.builder.core.set_tenant_policy_document(tenant, old);
        fixture.edge.tenant_policies().reload(tenant).await.unwrap();
        assert_eq!(fixture.edge.tenant_policies().version(tenant).unwrap().0, 2);
        assert_missing(&fixture.reply().await);
    }

    #[tokio::test]
    async fn a_document_whose_guest_profile_is_absent_is_refused() {
        let fixture = Fixture::new(true).await;
        let tenant = fixture.builder.tenant;
        let mut doc = fixture.document(2, true);
        doc.guest = Some(GuestDoc {
            enabled: true,
            profile_id: Uuid::now_v7(),
        });
        fixture.builder.core.set_tenant_policy_document(tenant, doc);
        assert!(fixture.edge.tenant_policies().reload(tenant).await.is_err());
        let unknown = json!({"enabled": true, "profileId": fixture.guest_profile, "extra": 1});
        assert!(serde_json::from_value::<GuestDoc>(unknown).is_err());
    }

    #[tokio::test]
    async fn a_grant_with_null_budgets_stays_401() {
        for key in [CALLS_PER_DAY, RECORDS_PER_DAY] {
            let fixture = Fixture::new(true).await;
            fixture.budget_value(key, Value::Null);
            let fixture = fixture.rebuilt().await;
            assert_missing(&fixture.reply().await);
            assert!(fixture.builder.ledger.debits().is_empty(), "{key}");
        }
    }

    #[tokio::test]
    async fn unknown_budget_is_503() {
        // A value outside its schema.
        for value in [json!(-1), json!("many")] {
            let fixture = Fixture::new(true).await;
            fixture.budget_value(CALLS_PER_DAY, value);
            let fixture = fixture.rebuilt().await;
            assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
            assert!(fixture.builder.ledger.debits().is_empty());
        }
        // A key missing from the registry: a guest grant before kn-core's definitions.
        let values = testing::tenant_values_with(&[], &[]);
        assert_eq!(budget(&values, CALLS_PER_DAY), Budget::Unknown);
    }

    #[tokio::test]
    async fn a_finite_budget_with_no_ledger_is_503() {
        let tenant = Uuid::now_v7();
        let policy = GuestPolicy::read(tenant, &json!(1), &json!(1), &json!(60)).unwrap();
        assert_eq!(
            NoLedger
                .debit(GuestDebit {
                    tenant,
                    calls_per_day: 1,
                    records_per_day: 1,
                    create: false,
                    policy,
                    request: TenantRequest {
                        tenant,
                        method: "GET".to_owned(),
                        surface: kn_rate::Surface::App,
                        path: "/api/orders".to_owned(),
                    },
                })
                .await,
            LedgerAnswer::Unavailable
        );
        let fixture = Fixture::new(true).await;
        fixture.builder.ledger.answer(LedgerAnswer::Unavailable);
        assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
        assert_eq!(fixture.edge.guest_slots().in_flight(fixture.builder.tenant), 0);
    }

    #[tokio::test]
    async fn a_spent_budget_is_429() {
        let fixture = Fixture::new(true).await;
        fixture.builder.ledger.answer(LedgerAnswer::Spent(Denial {
            key: kn_rate::wire::LimitingKey::GuestCalls,
            burst: 5,
            retry_after_ms: Some(1500),
        }));
        let answer = fixture.reply().await;
        assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(code(&answer), "RATE_LIMIT_EXCEEDED");
        assert_eq!(answer.headers[RETRY_AFTER], "2");
        assert_eq!(answer.headers["x-ratelimit-limit"], "5");
        assert_eq!(answer.headers["x-ratelimit-remaining"], "0");
    }

    #[tokio::test]
    async fn concurrency_cap_is_429() {
        let fixture = Fixture::new(true).await;
        fixture.budget_value(MAX_CONCURRENT, json!(2));
        let fixture = fixture.rebuilt().await;
        let tenant = fixture.builder.tenant;
        let first = fixture.plan("GET").await;
        // A clone is the same request: the slot goes with the last copy.
        let copy = first.clone();
        let second = fixture.plan("GET").await;
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 2);
        let answer = fixture.reply().await;
        assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(code(&answer), "RATE_LIMIT_EXCEEDED");
        assert_eq!(
            fixture.builder.ledger.debits().len(),
            2,
            "a refused request spends nothing"
        );
        drop(first);
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 2);
        drop(copy);
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 1);
        let _third = fixture.plan("GET").await;
        drop(second);
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 1);
    }

    #[tokio::test]
    async fn cap_429_has_retry_after_1_and_no_rate_headers() {
        let fixture = Fixture::new(true).await;
        fixture.budget_value(MAX_CONCURRENT, json!(1));
        let fixture = fixture.rebuilt().await;
        let held = fixture.plan("GET").await;
        let answer = fixture.reply().await;
        assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(answer.headers[RETRY_AFTER], "1");
        assert!(answer.headers.get("x-ratelimit-limit").is_none());
        assert!(answer.headers.get("x-ratelimit-remaining").is_none());
        assert_eq!(
            fixture.builder.ledger.debits().len(),
            1,
            "the slot comes before the ledger"
        );
        drop(held);
        fixture.plan("GET").await;
    }

    #[test]
    fn guest_max_concurrent_refuses_null_and_zero() {
        for value in [Value::Null, json!(0), json!(1025), json!("4")] {
            let values = testing::tenant_values_with(&[], &[(MAX_CONCURRENT, value)]);
            assert_eq!(max_concurrent(&values), None);
        }
    }

    #[test]
    fn the_cap_defaults_to_four_and_is_per_tenant() {
        assert_eq!(max_concurrent(&testing::guest_default_values()), Some(4));
        assert_eq!(
            max_concurrent(&testing::tenant_values_with(&[], &[])),
            None,
            "an undefined cap is unknown"
        );
        let slots = GuestSlots::default();
        let (one, two) = (Uuid::now_v7(), Uuid::now_v7());
        let held = slots.acquire(one, 1).unwrap();
        assert!(slots.acquire(one, 1).is_none());
        assert!(slots.acquire(two, 1).is_some());
        assert!(slots.acquire(two, 0).is_none());
        drop(held);
        assert_eq!(slots.in_flight(one), 0);
    }

    #[tokio::test]
    async fn no_guests_no_ledger_call() {
        let fixture = Fixture::new(false).await;
        assert_missing(&fixture.reply().await);
        assert!(fixture.builder.ledger.debits().is_empty());
    }

    #[tokio::test]
    async fn guests_do_not_count_toward_api_calls() {
        let fixture = Fixture::new(true).await;
        let _plan = fixture.plan("GET").await;
        assert_eq!(fixture.edge.api_calls().pending(), 0);
    }

    fn guest_admits(fixture: &Fixture) -> usize {
        fixture
            .builder
            .core
            .rate_admits()
            .iter()
            .filter(|admission| matches!(admission, Admission::Guest(_)))
            .count()
    }

    /// A tenant settings write reaches this edge: its view is dropped, then warmed again.
    async fn delivered(fixture: &Fixture) {
        let tenant = kn_db::TenantId::from_uuid(fixture.builder.tenant).unwrap();
        fixture
            .edge
            .settings()
            .apply(&config_delivery(
                "setting-values",
                Some(tenant),
                Uuid::now_v7(),
                ConfigChange::Updated,
            ))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_damaged_budget_on_a_tenant_with_no_guests_stays_401() {
        for key in [CALLS_PER_DAY, RECORDS_PER_DAY, MAX_CONCURRENT] {
            let fixture = Fixture::new(false).await;
            fixture.budget_value(key, json!("many"));
            let fixture = fixture.rebuilt().await;
            assert_missing(&fixture.reply().await);
            assert!(fixture.builder.ledger.debits().is_empty(), "{key}");
        }
    }

    #[tokio::test]
    async fn one_null_budget_closes_even_beside_an_unknown_one() {
        for (null, unknown) in [(CALLS_PER_DAY, RECORDS_PER_DAY), (RECORDS_PER_DAY, CALLS_PER_DAY)] {
            let fixture = Fixture::new(true).await;
            fixture.budget_value(null, Value::Null);
            fixture.budget_value(unknown, json!("many"));
            let fixture = fixture.rebuilt().await;
            assert_missing(&fixture.reply().await);
            assert!(fixture.builder.ledger.debits().is_empty(), "{null}");
        }
    }

    #[tokio::test]
    async fn unknown_guest_max_concurrent_or_burst_is_503() {
        for (key, value) in [
            (MAX_CONCURRENT, json!(0)),
            (MAX_CONCURRENT, json!("4")),
            (kn_rate::policy::GUEST_BURST_SECONDS, json!(0)),
            (kn_rate::policy::GUEST_BURST_SECONDS, json!(86_401)),
        ] {
            let fixture = Fixture::new(true).await;
            fixture.budget_value(key, value.clone());
            let fixture = fixture.rebuilt().await;
            assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
            assert!(fixture.builder.ledger.debits().is_empty(), "{key} = {value}");
            assert_eq!(fixture.edge.guest_slots().in_flight(fixture.builder.tenant), 0);
        }
    }

    #[tokio::test]
    async fn a_route_deny_spends_nothing() {
        let fixture = Fixture::new(true).await;
        let tenant = fixture.builder.tenant;
        let mut doc = test_document(
            tenant,
            2,
            BTreeMap::from([
                (fixture.member_profile, BTreeSet::from(["API_ACCESS".to_owned()])),
                (fixture.guest_profile, BTreeSet::new()),
            ]),
        );
        doc.guest = Some(GuestDoc {
            enabled: true,
            profile_id: fixture.guest_profile,
        });
        fixture.builder.core.set_tenant_policy_document(tenant, doc);
        fixture.edge.tenant_policies().reload(tenant).await.unwrap();
        assert_missing(&fixture.reply().await);
        assert!(fixture.builder.ledger.debits().is_empty());
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 0);
    }

    #[tokio::test]
    async fn budgets_then_grant_and_grant_then_budgets_both_open() {
        // Budgets first: the grant opens the tenant.
        let fixture = Fixture::new(false).await;
        assert_missing(&fixture.reply().await);
        let tenant = fixture.builder.tenant;
        fixture
            .builder
            .core
            .set_tenant_policy_document(tenant, fixture.document(2, true));
        fixture.edge.tenant_policies().reload(tenant).await.unwrap();
        fixture.plan("GET").await;

        // The grant first: the second budget opens it.
        let fixture = Fixture::new(true).await;
        fixture.budget_value(RECORDS_PER_DAY, Value::Null);
        let fixture = fixture.rebuilt().await;
        assert_missing(&fixture.reply().await);
        fixture.budget_value(RECORDS_PER_DAY, json!(10));
        delivered(&fixture).await;
        fixture.warm().await;
        fixture.plan("GET").await;
    }

    #[tokio::test]
    async fn clearing_a_budget_closes_guests_at_once() {
        let fixture = Fixture::new(true).await;
        fixture.plan("GET").await;
        fixture.budget_value(CALLS_PER_DAY, Value::Null);
        delivered(&fixture).await;
        // The dropped view is unknown: never open, and never a wait for the load.
        assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
        fixture.warm().await;
        assert_missing(&fixture.reply().await);
        assert_eq!(fixture.builder.ledger.debits().len(), 1);
    }

    #[tokio::test]
    async fn budget_spent_is_429_and_members_are_unaffected() {
        let fixture = Fixture::new(true).await;
        fixture.builder.ledger.answer(LedgerAnswer::Spent(Denial {
            key: kn_rate::wire::LimitingKey::GuestCalls,
            burst: 5,
            retry_after_ms: Some(60_000),
        }));
        assert_eq!(fixture.reply().await.status, StatusCode::TOO_MANY_REQUESTS);
        let member = testing::authorized(&fixture.builder, "GET", TARGET, &[]);
        let Decision::Forward(plan) = fixture.edge.decide(&member, Phase::Ready).await else {
            panic!("a member is not refused by a guest budget");
        };
        assert_eq!(assertion_claims(&plan)["sub"], fixture.builder.user.to_string());
        assert_eq!(
            fixture.builder.ledger.debits().len(),
            1,
            "a member spends no guest budget"
        );
    }

    #[tokio::test]
    async fn a_cold_view_is_503_and_a_guest_never_waits_on_the_load() {
        let fixture = Fixture::new(true).await;
        let tenant = fixture.builder.tenant;
        let loads = fixture.builder.layers.tenant_loads(tenant);
        fixture.builder.layers.pause_next_tenant();
        fixture.budget_value(CALLS_PER_DAY, json!(100));
        delivered(&fixture).await;
        let started = Instant::now();
        assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
        assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
        for _ in 0..100 {
            if fixture.builder.layers.tenant_loads(tenant) > loads {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            fixture.builder.layers.tenant_loads(tenant),
            loads + 1,
            "one background load"
        );
        assert!(fixture.builder.ledger.debits().is_empty());
        fixture.builder.layers.release_tenant();
        // A member joins the background load and is served from it.
        let member = testing::authorized(&fixture.builder, "GET", TARGET, &[]);
        assert!(matches!(
            fixture.edge.decide(&member, Phase::Ready).await,
            Decision::Forward(_)
        ));
        fixture.plan("GET").await;
        assert_eq!(fixture.builder.layers.tenant_loads(tenant), loads + 1);
    }

    #[tokio::test]
    async fn a_cold_view_on_a_tenant_with_no_guests_stays_401() {
        let fixture = Fixture::new(false).await;
        fixture.budget_value(CALLS_PER_DAY, json!(100));
        delivered(&fixture).await;
        assert_missing(&fixture.reply().await);
    }

    #[tokio::test]
    async fn a_disconnect_releases_the_guest_slot() {
        let fixture = Fixture::new(true).await;
        fixture.budget_value(MAX_CONCURRENT, json!(1));
        let fixture = fixture.rebuilt().await;
        let tenant = fixture.builder.tenant;
        let plan = fixture.plan("GET").await;
        // The proxy adapter holds the plan for the whole request; a disconnect drops its context.
        let request = tokio::spawn(async move {
            let _held = plan;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 1);
        assert_eq!(fixture.reply().await.status, StatusCode::TOO_MANY_REQUESTS);
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert_eq!(fixture.edge.guest_slots().in_flight(tenant), 0);
        fixture.plan("GET").await;
    }

    #[tokio::test]
    async fn guest_slot_is_taken_before_admission_and_bounds_core_calls() {
        let fixture = Fixture::through_admission().await;
        fixture.budget_value(MAX_CONCURRENT, json!(2));
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        let held = [fixture.plan("GET").await, fixture.plan("GET").await];
        for _ in 0..5 {
            let answer = fixture.reply().await;
            assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(answer.headers[RETRY_AFTER], "1");
        }
        assert_eq!(guest_admits(&fixture), 2, "a refused slot makes no admission call");
        drop(held);
        fixture.plan("GET").await;
        assert_eq!(guest_admits(&fixture), 3);
    }

    #[tokio::test]
    async fn guest_success_has_no_rate_headers() {
        let fixture = Fixture::through_admission().await;
        let plan = fixture.plan("GET").await;
        assert_eq!(guest_admits(&fixture), 1);
        for header in ["x-ratelimit-limit", "x-ratelimit-remaining", "x-ratelimit-reset"] {
            assert!(!plan.response.set.contains_key(header), "{header}");
        }
    }

    #[tokio::test]
    async fn guest_never_spends_the_tenant_key_even_at_zero() {
        let fixture = Fixture::through_admission().await;
        fixture.budget_value(kn_rate::policy::API_CALLS_PER_DAY, json!(0));
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        fixture.plan("GET").await;
        fixture.plan("POST").await;
        let admits = fixture.builder.core.rate_admits();
        assert_eq!(admits.len(), 2);
        assert!(admits.iter().all(|admission| matches!(admission, Admission::Guest(_))));
        assert_eq!(fixture.edge.api_calls().pending(), 0);
    }

    #[tokio::test]
    async fn exempt_address_spends_guest_keys() {
        let fixture = Fixture::through_admission().await;
        fixture
            .builder
            .layers
            .set_platform_value(kn_rate::policy::EXEMPT_CIDRS, json!(["0.0.0.0/0", "::/0"]));
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        fixture.plan("GET").await;
        assert_eq!(guest_admits(&fixture), 1, "guest keys are never exempt");
    }

    #[tokio::test]
    async fn guest_memo_makes_no_core_call_and_clears_on_policy_change() {
        let fixture = Fixture::through_admission().await;
        fixture.builder.core.rate_reply(RateReply::Deny {
            key: kn_rate::wire::LimitingKey::GuestCalls,
            burst: 4,
            retry_after_ms: Some(600_000),
        });
        for _ in 0..3 {
            assert_eq!(fixture.reply().await.status, StatusCode::TOO_MANY_REQUESTS);
        }
        assert_eq!(guest_admits(&fixture), 1, "the memo answered");
        // A new guest policy is another revision: the held denial no longer applies.
        fixture.budget_value(CALLS_PER_DAY, json!(200));
        delivered(&fixture).await;
        fixture.warm().await;
        fixture.plan("GET").await;
        assert_eq!(guest_admits(&fixture), 2);
    }

    #[tokio::test]
    async fn zero_guest_budget_stays_in_the_memo_until_it_clears() {
        let fixture = Fixture::through_admission().await;
        fixture.builder.core.rate_reply(RateReply::Deny {
            key: kn_rate::wire::LimitingKey::GuestRecords,
            burst: 0,
            retry_after_ms: None,
        });
        for _ in 0..3 {
            let answer = reply(fixture.decide("POST").await);
            assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
            assert!(answer.headers.get(RETRY_AFTER).is_none());
        }
        assert_eq!(guest_admits(&fixture), 1, "a zero budget never refills");
        fixture.edge.admission().clear_memo();
        fixture.plan("POST").await;
        assert_eq!(guest_admits(&fixture), 2);
    }

    #[tokio::test]
    async fn open_tenant_with_no_authority_is_503() {
        let builder = EdgeBuilder::new().guest_through_admission();
        let fixture = Fixture::with(builder, true).await;
        fixture.edge.admission().tick().await;
        assert_retry_503(&fixture.reply().await, "RATE_LIMIT_UNAVAILABLE");
        assert_eq!(fixture.builder.core.rate_contexts(), 0);
        assert!(fixture.builder.core.rate_admits().is_empty());
        assert_eq!(fixture.edge.guest_slots().in_flight(fixture.builder.tenant), 0);
    }

    #[tokio::test]
    async fn stale_null_view_stays_401() {
        // The view reads `null` while the database may already hold a value: guests stay
        // closed, never admitted on a guess, and the ledger is not asked.
        let fixture = Fixture::through_admission().await;
        fixture.budget_value(CALLS_PER_DAY, Value::Null);
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        fixture.budget_value(CALLS_PER_DAY, json!(100));
        assert_missing(&fixture.reply().await);
        assert!(fixture.builder.core.rate_admits().is_empty());
    }

    #[tokio::test]
    async fn a_credential_on_a_guest_route_spends_tenant_keys_only() {
        let fixture = Fixture::through_admission().await;
        fixture.budget_value(kn_rate::policy::API_CALLS_PER_DAY, json!(1000));
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        let member = testing::authorized(&fixture.builder, "POST", TARGET, &[]);
        let Decision::Forward(plan) = fixture.edge.decide(&member, Phase::Ready).await else {
            panic!("not forwarded");
        };
        assert_eq!(plan.response.set["x-ratelimit-limit"], "100");
        let admits = fixture.builder.core.rate_admits();
        assert_eq!(admits.len(), 1);
        assert!(matches!(&admits[0], Admission::Postauth(body) if body.user_id == fixture.builder.user));
    }

    #[tokio::test]
    async fn pat_ip_applies_on_a_guest_route() {
        let fixture = Fixture::new(true).await;
        fixture
            .builder
            .layers
            .set_platform_value(kn_rate::policy::AUTHORITY_INSTALLED, json!(true));
        fixture
            .builder
            .layers
            .set_platform_value(kn_rate::policy::PAT_LOOKUP_PER_MINUTE, json!(5));
        let expires = jiff::Timestamp::now() + jiff::Span::new().hours(1);
        let (token, _, _) = fixture
            .builder
            .core
            .add_pat(fixture.builder.tenant, fixture.builder.user, expires);
        let fixture = fixture.rebuilt().await;
        fixture.edge.admission().tick().await;
        let authorization = format!("Bearer {token}");
        let head = testing::head("GET", TARGET, &[("authorization", authorization.as_str())]);
        assert!(matches!(
            fixture.edge.decide(&head, Phase::Ready).await,
            Decision::Forward(_)
        ));
        let admits = fixture.builder.core.rate_admits();
        assert_eq!(admits.len(), 1);
        assert!(matches!(&admits[0], Admission::Preauth(body) if body.pat_lookup));
        assert!(fixture.builder.ledger.debits().is_empty());
    }
}
