//! Integration tests of quotas (kn-dev spec p2/06 §6): the quota stage on a migrated database
//! with core's package and seeded tier values, the `period` meter, and the internal usage report.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use core_metadata::loader::Loader;
use core_metadata::store::Tx;
use core_metadata::{Actor, Pipeline, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_model::kernel::USERS;
use core_outbox::Emitter;
use core_settings::TenantScopes;
use core_settings::internal::{QuotaUsageState, quota_usage};
use core_settings::quota::{MeterError, Period, Quota, QuotaMeter, Quotas};
use core_tenancy::TenantRegistry;
use kn_config::Secret;
use kn_db::testing::TestDatabase;
use kn_db::{Db, SchemaName, TenantId, TenantScope};
use kn_settings::Settings;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::testing::{INTERNAL_TOKEN, migrated};

const API_CALLS: &str = "quota.api-calls-per-day";
const USERS_QUOTA: &str = "quota.max-users";

struct Fixture {
    tdb: TestDatabase,
    db: Db,
    settings: Settings,
    tenants: TenantRegistry,
    quotas: Quotas,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    emitter: Emitter,
}

async fn emitter(db: &Db) -> Emitter {
    crate::testing::emitter_on(db).await
}

impl Fixture {
    /// A tier value of `quota.api-calls-per-day` as an install from before spec p2/18 holds it,
    /// or a tier's value an operator wrote: its row and `SEEDED` provenance.
    async fn seeded_tier_value(&self, tier: &str, value: Value) -> Uuid {
        let mut tx = self.db.begin_platform("test").await.unwrap();
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
             SELECT $1, 'tier', t.id, $2, $3, now() FROM tier t WHERE t.code = $4",
        )
        .bind(id)
        .bind(API_CALLS)
        .bind(&value)
        .bind(tier)
        .execute(tx.conn())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO package_platform_resource \
             (id, package_key, resource_type, natural_key, resource_id, content_hash, package_version, state, updated_at) \
             VALUES ($1, 'core', 'setting-platform-values', $2, $3, 'hash', '1', 'SEEDED', now())",
        )
        .bind(Uuid::now_v7())
        .bind(format!("tier|{tier}|{API_CALLS}"))
        .bind(id)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn tier_value(&self, tier: &str) -> Option<Value> {
        let mut tx = self.db.begin_platform("test").await.unwrap();
        let value: Option<Value> = sqlx::query_scalar(
            "SELECT v.value FROM setting_platform_value v JOIN tier t ON t.id = v.tier_id \
             WHERE t.code = $1 AND v.key = $2",
        )
        .bind(tier)
        .bind(API_CALLS)
        .fetch_optional(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        value
    }

    /// The step's row gone, as on an install that has not run it.
    async fn forget_seed_step(&self) {
        let mut tx = self.db.begin_platform("test").await.unwrap();
        sqlx::query("DELETE FROM migrate_once_step WHERE name = $1")
            .bind(crate::quota::REMOVE_API_CALL_TIER_SEEDS)
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn deleted_value_events(&self) -> i64 {
        let mut tx = self.db.begin_platform("test").await.unwrap();
        let count = sqlx::query_scalar(
            "SELECT count(*) FROM platform_outbox WHERE convert_from(payload, 'UTF8') LIKE '%setting-platform-values%' \
             AND convert_from(payload, 'UTF8') LIKE '%\"deleted\"%'",
        )
        .fetch_one(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        count
    }

    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let tenants = TenantRegistry::new(db.clone());
        let settings = crate::settings::over(&db, &tenants);
        settings.load().await.unwrap();
        let quotas = Quotas::new(db.clone(), settings.clone());
        quotas.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(&db)).unwrap();
        let emitter = emitter(&db).await;
        let pipeline =
            Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone()).with_quota(Arc::new(quotas.clone()));
        Self {
            tdb,
            db,
            settings,
            tenants,
            quotas,
            registry,
            pipeline,
            emitter,
        }
    }

    /// A new tenant on `edition` with core's package installed.
    async fn tenant(&self, slug: &str, edition: &str, status: &str) -> TenantScope {
        let id = TenantId::generate();
        let schema = format!("t_{}", slug.replace('-', "_"));
        let mut tx = crate::testing::security_fixture_tx(&self.db, &[id]).await;
        sqlx::query(
            "INSERT INTO tenant(id,slug,data_schema,name,edition,status,updated_at) VALUES($1,$2,$3,$4,$5,$6,now())",
        )
        .bind(id.as_uuid())
        .bind(slug)
        .bind(&schema)
        .bind(format!("Tenant {slug}"))
        .bind(edition)
        .bind(status)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let loader = Loader::new(self.registry.clone(), self.emitter.clone());
        let mut tx = self.db.begin_platform("package-install").await.unwrap();
        let pending = loader.install(&mut tx, id, &mut Vec::new()).await.unwrap();
        // Its root (kn-dev spec p9/01), as provisioning makes it: a user's profile is its root
        // assignment's (p9/02 R3).
        for statement in [
            "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type, status) \
             VALUES ($1, $1, NULL, 'Root', 'root', 'ACTIVE')",
            "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $1, $1, 0)",
        ] {
            sqlx::query(statement)
                .bind(id.as_uuid())
                .execute(tx.conn())
                .await
                .unwrap();
        }
        self.emitter.outbox().commit_platform(tx, pending).await.unwrap();
        TenantScope::new(id, SchemaName::parse(&schema).unwrap())
    }

    /// Creates an internal `ACTIVE` user of `tenant` as a platform admin, committed.
    async fn create_user(&self, pipeline: &Pipeline, tenant: &TenantScope, n: usize) -> Result<(), WriteError> {
        let actor = Actor::PlatformAdmin {
            user_id: Uuid::now_v7(),
            home_tenant_id: tenant.id(),
        };
        let request = Request::testing(&actor, None, None);
        let collection = self.registry.get(USERS).unwrap();
        let body = json!({"email": format!("user{n}@example.test"), "userType": "INTERNAL", "status": "ACTIVE"});
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                collection,
                body.as_object().unwrap().clone(),
            )
            .await;
        match written {
            Ok(written) => {
                self.emitter.outbox().commit(tx, written.pending).await.unwrap();
                Ok(())
            }
            Err(error) => {
                tx.rollback().await.unwrap();
                Err(error)
            }
        }
    }

    async fn seats(&self, tenant: &TenantScope) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND user_type = 'INTERNAL' \
             AND status IN ('ACTIVE', 'LOCKED', 'PENDING_ACTIVATION')",
        )
        .bind(tenant.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    async fn usage_rows(&self, tenant: TenantId) -> Vec<(String, i64)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT to_json(period_start) #>> '{}', used FROM quota_usage WHERE tenant_id = $1 ORDER BY period_start",
        )
        .bind(tenant.as_uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// A child of `tenant`'s root (kn-dev spec p9/11 R26's fixtures), written as the tree
    /// would: the node and its two closure rows.
    async fn child_node(&self, tenant: TenantId) -> Uuid {
        let mut admin = self.tdb.admin().await;
        let node = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO org_node_type (id, tenant_id, name, display_name, allowed_parents) \
             VALUES ($1, $2, 'usage-branch', 'Usage branch', '[\"root\"]') ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(tenant.as_uuid())
        .execute(&mut admin)
        .await
        .unwrap();
        for statement in [
            "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type, status) \
             VALUES ($2, $1, $1, 'Branch', 'usage-branch', 'ACTIVE')",
            "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES \
             ($1, $1, $2, 1), ($1, $2, $2, 0)",
        ] {
            sqlx::query(statement)
                .bind(tenant.as_uuid())
                .bind(node)
                .execute(&mut admin)
                .await
                .unwrap();
        }
        node
    }

    /// `org_node_period_usage`'s rows of `tenant`: `(node, used)`, by node.
    async fn node_usage_rows(&self, tenant: TenantId) -> Vec<(Uuid, i64)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT org_node_id, used FROM org_node_period_usage WHERE tenant_id = $1 ORDER BY org_node_id")
            .bind(tenant.as_uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    fn report_state(&self) -> QuotaUsageState {
        QuotaUsageState::new(
            self.db.clone(),
            QuotaMeter::new(self.quotas.clone()),
            Arc::new(self.tenants.clone()) as Arc<dyn TenantScopes>,
            std::time::Duration::from_secs(10),
            Secret::new(INTERNAL_TOKEN.to_owned()),
        )
    }

    async fn report(&self, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut headers = HeaderMap::new();
        if let Some(token) = token {
            headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
            );
        }
        let response = quota_usage(
            State(self.report_state()),
            headers,
            Bytes::from(serde_json::to_vec(&body).unwrap()),
        )
        .await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

fn today() -> String {
    Period::Day.start_of(jiff::Timestamp::now()).to_string()
}

/// C5: 20 concurrent creates against the seat limit of `FREE` (5): exactly the free seats commit.
#[sqlx::test(migrations = false)]
async fn concurrent_consumes_never_pass_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenant("seats", "FREE", "ACTIVE").await;
    let before = f.seats(&tenant).await;
    assert_eq!(f.quotas.limit_of(tenant.id(), USERS_QUOTA).await.unwrap(), Some(5));
    let f = Arc::new(f);
    let mut tasks = tokio::task::JoinSet::new();
    for n in 0..20 {
        let (f, tenant) = (f.clone(), tenant.clone());
        tasks.spawn(async move { f.create_user(&f.pipeline, &tenant, n).await });
    }
    let mut refused = 0;
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result.unwrap() {
            assert_eq!(error.code(), core_metadata::quota::QUOTA_EXCEEDED, "{error:?}");
            refused += 1;
        }
    }
    assert_eq!(f.seats(&tenant).await, 5);
    assert_eq!(refused, 20 - (5 - before));
}

/// C11: a count that fails fails the write.
#[sqlx::test(migrations = false)]
async fn a_failing_count_fails_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenant("broken", "PROFESSIONAL", "ACTIVE").await;
    let broken = Quota {
        key: USERS_QUOTA.into(),
        label: "Users".into(),
        spec: serde_json::from_value(
            json!({"counter": "count", "collection": "users", "where": {"userType": ["INTERNAL"]}, "per": "nope"}),
        )
        .unwrap(),
    };
    let pipeline = f
        .pipeline
        .clone()
        .with_quota(Arc::new(Quotas::fixed(vec![broken], f.settings.clone())));
    let error = f.create_user(&pipeline, &tenant, 1).await.unwrap_err();
    assert_eq!(error.status(), 500, "{error:?}");
    assert_eq!(f.seats(&tenant).await, 0);
}

/// R13, C13: `record` adds to the current UTC day's row; another period is another row.
#[sqlx::test(migrations = false)]
async fn record_adds_per_utc_day(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenant("meter", "FREE", "ACTIVE").await;
    let meter = QuotaMeter::new(f.quotas.clone());
    let mut tx =
        f.db.begin_tenant(&tenant, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    meter.record(&mut tx, API_CALLS, 7).await.unwrap();
    let usage = meter.record(&mut tx, API_CALLS, 20_000).await.unwrap();
    assert_eq!(usage.used, 20_007, "record never refuses");
    let yesterday = Period::Day.start_of(jiff::Timestamp::now()) - jiff::SignedDuration::from_hours(24);
    meter.record_at(&mut tx, API_CALLS, yesterday, 3).await.unwrap();
    assert!(matches!(
        meter.record(&mut tx, USERS_QUOTA, 1).await,
        Err(MeterError::NotPeriod(_))
    ));
    tx.commit().await.unwrap();
    let rows = f.usage_rows(tenant.id()).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, 3);
    assert_eq!(rows[1].1, 20_007);
}

/// `consume` refuses past the limit (a tenant value of 10000 a day: spec p2/18 seeds none) and
/// leaves the usage as it was.
#[sqlx::test(migrations = false)]
async fn consume_refuses_past_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenant("consume", "FREE", "ACTIVE").await;
    let mut tx =
        f.db.begin_tenant(&tenant, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
         VALUES ($1, $2, 'tenant', $3, '10000', now())",
    )
    .bind(Uuid::now_v7())
    .bind(tenant.id().as_uuid())
    .bind(API_CALLS)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let meter = QuotaMeter::new(f.quotas.clone());
    let mut tx =
        f.db.begin_tenant(&tenant, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(meter.consume(&mut tx, API_CALLS, 9_999).await.unwrap().used, 9_999);
    match meter.consume(&mut tx, API_CALLS, 2).await {
        Err(MeterError::Exceeded { limit, used, .. }) => assert_eq!((limit, used), (10_000, 9_999)),
        other => panic!("expected Exceeded, got {other:?}"),
    }
    assert_eq!(meter.consume(&mut tx, API_CALLS, 1).await.unwrap().used, 10_000);
    // What was reserved and not used is given back, never below zero.
    assert_eq!(meter.record(&mut tx, API_CALLS, -400).await.unwrap().used, 9_600);
    assert_eq!(meter.consume(&mut tx, API_CALLS, 400).await.unwrap().used, 10_000);
    assert_eq!(meter.record(&mut tx, API_CALLS, -20_000).await.unwrap().used, 0);
    tx.commit().await.unwrap();
}

/// D8: a report is recorded per tenant, one `TenantTx` each.
#[sqlx::test(migrations = false)]
async fn internal_report_records_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.tenant("report-a", "FREE", "ACTIVE").await;
    let b = f.tenant("report-b", "FREE", "SUSPENDED").await;
    let day = today();
    let entry = |t: &TenantScope, amount: i64| json!({"tenantId": t.id().as_uuid(), "key": API_CALLS, "periodStart": day, "amount": amount});
    let (status, body) = f
        .report(
            Some(INTERNAL_TOKEN),
            json!({"entries": [entry(&a, 5), entry(&b, 2), entry(&a, 1)]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"recorded": 3, "skipped": 0}));
    assert_eq!(f.usage_rows(a.id()).await[0].1, 6);
    assert_eq!(f.usage_rows(b.id()).await[0].1, 2, "a suspended tenant still counts");
}

/// Kn-dev spec p9/11 R26: an entry's node gets its own row beside the tenant's total, the root
/// included; reports add up per node.
#[sqlx::test(migrations = false)]
async fn usage_report_records_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.tenant("node-report", "FREE", "ACTIVE").await;
    let root = a.id().as_uuid();
    let branch = f.child_node(a.id()).await;
    let day = today();
    let entry = |node: Uuid, amount: i64| json!({"tenantId": root, "key": API_CALLS, "periodStart": day, "amount": amount, "orgNodeId": node});
    let (status, body) = f
        .report(
            Some(INTERNAL_TOKEN),
            json!({"entries": [entry(branch, 4), entry(root, 2), entry(branch, 1)]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"recorded": 3, "skipped": 0}));
    assert_eq!(
        f.usage_rows(a.id()).await[0].1,
        7,
        "the tenant's total counts every node"
    );
    let mut expected = vec![(root, 2), (branch, 5)];
    expected.sort();
    assert_eq!(f.node_usage_rows(a.id()).await, expected);
}

/// Kn-dev spec p9/11 R26: a node the tenant no longer has records only the tenant's total.
#[sqlx::test(migrations = false)]
async fn unknown_node_records_only_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.tenant("node-gone", "FREE", "ACTIVE").await;
    let day = today();
    let entries = json!({"entries": [
        {"tenantId": a.id().as_uuid(), "key": API_CALLS, "periodStart": day, "amount": 3, "orgNodeId": Uuid::now_v7()}
    ]});
    let (status, body) = f.report(Some(INTERNAL_TOKEN), entries).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"recorded": 1, "skipped": 0}));
    assert_eq!(f.usage_rows(a.id()).await[0].1, 3);
    assert_eq!(f.node_usage_rows(a.id()).await, Vec::new());
}

/// Any invalid entry fails the whole report; nothing is recorded.
#[sqlx::test(migrations = false)]
async fn internal_report_refuses_a_bad_entry_whole(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.tenant("bad-report", "FREE", "ACTIVE").await;
    let day = today();
    let good = json!({"tenantId": a.id().as_uuid(), "key": API_CALLS, "periodStart": day, "amount": 5});
    for bad in [
        json!({"tenantId": a.id().as_uuid(), "key": USERS_QUOTA, "periodStart": day, "amount": 5}),
        json!({"tenantId": a.id().as_uuid(), "key": API_CALLS, "periodStart": "2026-01-01T01:00:00Z", "amount": 5}),
        json!({"tenantId": a.id().as_uuid(), "key": API_CALLS, "periodStart": day, "amount": 0}),
    ] {
        let (status, _) = f
            .report(Some(INTERNAL_TOKEN), json!({"entries": [good.clone(), bad]}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(f.usage_rows(a.id()).await, Vec::new());
}

/// An entry for an unknown or `DECOMMISSIONED` tenant is skipped.
#[sqlx::test(migrations = false)]
async fn internal_report_skips_unknown_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let gone = f.tenant("gone", "FREE", "DECOMMISSIONED").await;
    let day = today();
    let entries = json!({"entries": [
        {"tenantId": Uuid::now_v7(), "key": API_CALLS, "periodStart": day, "amount": 5},
        {"tenantId": gone.id().as_uuid(), "key": API_CALLS, "periodStart": day, "amount": 5}
    ]});
    let (status, body) = f.report(Some(INTERNAL_TOKEN), entries).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"recorded": 0, "skipped": 2}));
    assert_eq!(f.usage_rows(gone.id()).await, Vec::new());
}

/// Authenticated as every internal call.
#[sqlx::test(migrations = false)]
async fn internal_report_requires_internal_auth(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.tenant("auth", "FREE", "ACTIVE").await;
    let entries =
        json!({"entries": [{"tenantId": a.id().as_uuid(), "key": API_CALLS, "periodStart": today(), "amount": 5}]});
    assert_eq!(f.report(None, entries.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(f.report(Some("wrong"), entries).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(f.usage_rows(a.id()).await, Vec::new());
}

/// Spec p2/18 → Seed change in kn-core: only rows that still hold their literal leave; a changed
/// value is a limit the operator chose.
#[sqlx::test(migrations = false)]
async fn migrate_removes_only_unchanged_api_call_tier_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.forget_seed_step().await;
    f.seeded_tier_value("FREE", json!(10_000)).await;
    f.seeded_tier_value("PROFESSIONAL", json!(250_000)).await;
    f.seeded_tier_value("UNLIMITED", Value::Null).await;
    crate::quota::remove_api_call_tier_seeds(&f.db).await.unwrap();
    assert_eq!(f.tier_value("FREE").await, None);
    assert_eq!(f.tier_value("UNLIMITED").await, None);
    assert_eq!(f.tier_value("PROFESSIONAL").await, Some(json!(250_000)));
}

/// The step runs once: the row it kept keeps `SEEDED`, and a later write of a seed literal is the
/// operator's.
#[sqlx::test(migrations = false)]
async fn second_migrate_keeps_a_kept_row_set_back_to_a_seed_literal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.forget_seed_step().await;
    let id = f.seeded_tier_value("ENTERPRISE", json!(2_000_000)).await;
    crate::quota::remove_api_call_tier_seeds(&f.db).await.unwrap();
    let mut tx = f.db.begin_platform("test").await.unwrap();
    sqlx::query("UPDATE setting_platform_value SET value = '1000000'::jsonb WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    crate::quota::remove_api_call_tier_seeds(&f.db).await.unwrap();
    assert_eq!(f.tier_value("ENTERPRISE").await, Some(json!(1_000_000)));
}

/// Each removal emits the resource's `ConfigChanged`, and a rerun adds nothing.
#[sqlx::test(migrations = false)]
async fn removal_broadcasts_and_reruns_clean(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.forget_seed_step().await;
    f.seeded_tier_value("FREE", json!(10_000)).await;
    f.seeded_tier_value("ENTERPRISE", json!(1_000_000)).await;
    let before = f.deleted_value_events().await;
    crate::quota::remove_api_call_tier_seeds(&f.db).await.unwrap();
    assert_eq!(f.deleted_value_events().await, before + 2);
    crate::quota::remove_api_call_tier_seeds(&f.db).await.unwrap();
    assert_eq!(f.deleted_value_events().await, before + 2);
}

/// Kn-dev spec p4/02 C17: a module's service principal is not a seat. At the limit, an install
/// still gets its principal, and the seats stay where they were.
#[sqlx::test(migrations = false)]
async fn service_users_count_toward_no_user_quota(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_modules::principals::{Grants, Install, Principals};

    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenant("principals", "FREE", "ACTIVE").await;
    let limit = f.quotas.limit_of(tenant.id(), USERS_QUOTA).await.unwrap().unwrap();
    for n in 0..usize::try_from(limit).unwrap() {
        f.create_user(&f.pipeline, &tenant, n).await.unwrap();
    }
    assert_eq!(f.seats(&tenant).await, limit);
    let principals = Principals::new(f.pipeline.clone());
    for _ in 0..2 {
        let install = Install {
            id: Uuid::now_v7(),
            module_id: "sample-sync",
            correlation_id: None,
        };
        let mut tx =
            f.db.begin_tenant(&tenant, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let done = principals
            .create(&mut tx, &install, "Sample sync", &Grants::default())
            .await
            .unwrap();
        f.emitter.outbox().commit(tx, done.pending).await.unwrap();
    }
    assert_eq!(f.seats(&tenant).await, limit);
    let error = f.create_user(&f.pipeline, &tenant, 99).await.unwrap_err();
    assert_eq!(error.code(), core_metadata::quota::QUOTA_EXCEEDED, "{error:?}");
    let mut admin = f.tdb.admin().await;
    let services: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND user_type = 'SERVICE'")
            .bind(tenant.id().as_uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(services, 2);
}
