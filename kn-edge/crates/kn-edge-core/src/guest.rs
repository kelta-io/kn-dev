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
    use crate::clients::CoreApi as _;
    use crate::pipeline::{Decision, Edge, ForwardPlan, Phase, Reply};
    use crate::tenant_policies::{GuestDoc, GuestGate, TenantPolicyDoc, test_document};
    use crate::testing::{self, EdgeBuilder};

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
            let builder = EdgeBuilder::new();
            let member_profile = builder
                .core
                .principal(builder.tenant, builder.user)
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
            fixture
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
}
