//! The ledger on a migrated database (kn-dev spec p2/18 §6), on a test provider: a plpgsql
//! `kn_infra.rate_clock_sample_v1()` over a table the test moves by hand, so time is exact.

#![allow(clippy::unwrap_used)]

use core_settings::TenantTable;
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId};
use kn_rate::policy::Surface;
use kn_rate::wire::{
    Admission, CloseThrough, CloseThroughKind, Context, Decision, Guest, LimitingKey, Postauth, Preauth, Verdict,
};
use kn_rate::{GuestPolicy, IpPolicy, TenantPolicy};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::operator::{self, ClearScope, Exit};
use super::{Refusal, Unavailable, ledger, recovery};
use crate::testing::{clock_provider, migrated};

const SEC: i64 = 1_000_000_000;
/// The credential generation of the tests' internal token.
const GENERATION: &str = "1111111111111111111111111111111111111111111111111111111111111111";

struct Fixture {
    tdb: TestDatabase,
    db: Db,
    tenants: TenantTable,
    tenant: Uuid,
    other: Uuid,
}

async fn guest_definitions(tdb: &TestDatabase) {
    let mut admin = tdb.admin().await;
    for (key, default) in [
        ("quota.guest-api-calls-per-day", "null"),
        ("quota.guest-records-per-day", "null"),
    ] {
        sqlx::query(
            "INSERT INTO setting_definition (id, key, label, category, schema, default_value, allowed_scopes, \
             exposure, owner, updated_at) VALUES ($1, $2, $2, 'quota', '{}', $3::jsonb, '[\"tenant\"]', 'admin', 'core', now()) \
             ON CONFLICT (key) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(key)
        .bind(default)
        .execute(&mut admin)
        .await
        .unwrap();
    }
}

impl Fixture {
    async fn without_provider(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = migrated(pool, connect).await;
        guest_definitions(&tdb).await;
        let db = tdb.db();
        let mut ids = Vec::new();
        for slug in ["alpha", "beta"] {
            let id = TenantId::generate();
            let mut tx = crate::testing::security_fixture_tx(&db, &[id]).await;
            sqlx::query(
                "INSERT INTO tenant(id,slug,data_schema,name,edition,status,updated_at) \
                 VALUES($1,$2,$3,$2,'FREE','ACTIVE',now())",
            )
            .bind(id.as_uuid())
            .bind(slug)
            .bind(format!("t_{slug}"))
            .execute(tx.conn())
            .await
            .unwrap();
            // A provisioned tenant's definition row of `setting-values`: a tenant `clear` writes
            // the value's `record_version` against it.
            sqlx::query(
                "INSERT INTO collection (id, tenant_id, name, active, system_collection, current_version, updated_at, id_prefix) \
                 VALUES ($1, $2, 'setting-values', true, true, 1, now(), 'sva')",
            )
            .bind(Uuid::now_v7())
            .bind(id.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
            tx.commit().await.unwrap();
            ids.push(id.as_uuid());
        }
        let tenants = TenantTable::new(db.clone());
        Self {
            tdb,
            db,
            tenants,
            tenant: ids[0],
            other: ids[1],
        }
    }

    /// With a provider and an installed authority.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let fixture = Self::without_provider(pool, connect).await;
        clock_provider(&fixture.tdb).await;
        assert_eq!(fixture.install().await.0, Exit::Ok);
        fixture
    }

    async fn install(&self) -> (Exit, String) {
        let mut out = Vec::new();
        let exit = operator::install(&self.db, &mut out).await.unwrap();
        (exit, String::from_utf8(out).unwrap())
    }

    async fn check(&self) -> (Exit, String) {
        let mut out = Vec::new();
        let exit = operator::check(&self.db, &mut out).await.unwrap();
        (exit, String::from_utf8(out).unwrap())
    }

    async fn clear(&self, key: &str, scope: ClearScope) -> (Exit, String) {
        let mut out = Vec::new();
        let exit = operator::clear(&self.db, &self.tenants, key, &scope, &mut out)
            .await
            .unwrap();
        (exit, String::from_utf8(out).unwrap())
    }

    async fn sql(&self, statement: &'static str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }

    async fn scalar_i64(&self, statement: &'static str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(statement).fetch_one(&mut admin).await.unwrap()
    }

    async fn advance(&self, ns: i64) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE kn_infra.test_clock SET tick = tick + $1")
            .bind(ns)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn tenant_value(&self, tenant: Uuid, key: &str, value: &Value) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
             VALUES ($1, $2, 'tenant', $3, $4, now()) \
             ON CONFLICT (tenant_id, scope, profile_id, user_id, org_node_id, key) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(key)
        .bind(value)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    async fn platform_value(&self, key: &str, value: &Value) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES ($1, 'platform', $2, $3, now()) \
             ON CONFLICT (scope, tier_id, key) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(Uuid::now_v7())
        .bind(key)
        .bind(value)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// `tenant`'s tree (kn-dev spec p9/11's fixtures): root → A → A1, and B; returns
    /// `(a, a1, b)`.
    async fn tree(&self, tenant: Uuid) -> (Uuid, Uuid, Uuid) {
        let mut admin = self.tdb.admin().await;
        for name in ["root", "branch"] {
            sqlx::query(
                "INSERT INTO org_node_type (id, tenant_id, name, display_name, allowed_parents) \
                 VALUES ($1, $2, $3, $3, '[]') ON CONFLICT DO NOTHING",
            )
            .bind(Uuid::now_v7())
            .bind(tenant)
            .bind(name)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        let (a, a1, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        for (node, parent, kind) in [
            (tenant, None, "root"),
            (a, Some(tenant), "branch"),
            (a1, Some(a), "branch"),
            (b, Some(tenant), "branch"),
        ] {
            sqlx::query(
                "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($1, $2, $3, 'n', $4)",
            )
            .bind(node)
            .bind(tenant)
            .bind(parent)
            .bind(kind)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        for (ancestor, descendant, depth) in [
            (tenant, tenant, 0),
            (tenant, a, 1),
            (tenant, a1, 2),
            (tenant, b, 1),
            (a, a, 0),
            (a, a1, 1),
            (a1, a1, 0),
            (b, b, 0),
        ] {
            sqlx::query(
                "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $2, $3, $4)",
            )
            .bind(tenant)
            .bind(ancestor)
            .bind(descendant)
            .bind(depth)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        (a, a1, b)
    }

    /// An `org-node` value of `rate.node-share` at `node`.
    async fn node_share(&self, tenant: Uuid, node: Uuid, value: &Value) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_value (id, tenant_id, scope, org_node_id, key, value, updated_at) \
             VALUES ($1, $2, 'org-node', $3, $4, $5, now())",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(node)
        .bind(kn_rate::policy::NODE_SHARE)
        .bind(value)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// The heads' kinds, sorted.
    async fn head_kinds(&self) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT key_kind FROM rate_tenant_head ORDER BY key_kind")
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    async fn context(&self) -> Context {
        ledger::create_context(&self.db, Uuid::now_v7(), GENERATION)
            .await
            .unwrap()
    }

    async fn admit(&self, body: &Admission) -> Result<Decision, Refusal> {
        ledger::admit(&self.db, &self.tenants, body).await
    }

    async fn admit_apps(&self, apps: &dyn ledger::AppBudgets, body: &Admission) -> Result<Decision, Refusal> {
        ledger::admit_with(&self.db, &self.tenants, apps, body).await
    }
}

/// A registry of one app's own budget (kn-dev spec p10/15 R17).
struct OneApp(&'static str, Option<u32>);

impl ledger::AppBudgets for OneApp {
    fn rate_limit_per_minute(&self, _tenant: Uuid, client_id: &str) -> Option<u32> {
        (client_id == self.0).then_some(self.1).flatten()
    }
}

/// [`postauth`] of an `app` token's client id.
fn postauth_app(context: &Context, sequence: u64, tenant: Uuid, user: Uuid, app: &str, revision: &str) -> Admission {
    match postauth(context, sequence, tenant, user, revision) {
        Admission::Postauth(mut body) => {
            body.app_id = Some(app.to_owned());
            Admission::Postauth(body)
        }
        other => other,
    }
}

fn tenant_revision(tenant: Uuid, per_day: Value, share: Value) -> String {
    tenant_revision_with(tenant, per_day, share, 10)
}

fn tenant_revision_with(tenant: Uuid, per_day: Value, share: Value, burst_seconds: u64) -> String {
    TenantPolicy::read(tenant, &per_day, &share, &json!(burst_seconds))
        .unwrap()
        .revision()
}

fn postauth(context: &Context, sequence: u64, tenant: Uuid, user: Uuid, revision: &str) -> Admission {
    Admission::Postauth(Postauth {
        context_id: context.context_id,
        sequence,
        closed_through: 0,
        policy_revision: revision.to_owned(),
        timeout_ms: 5000,
        method: "GET".to_owned(),
        surface: Surface::App,
        path: "/api/orders".to_owned(),
        tenant_id: tenant,
        user_id: user,
        org_node_id: None,
        app_id: None,
    })
}

/// [`postauth`] bound at `node` (kn-dev spec p9/11 R21).
fn postauth_at(context: &Context, sequence: u64, tenant: Uuid, user: Uuid, node: Uuid, revision: &str) -> Admission {
    match postauth(context, sequence, tenant, user, revision) {
        Admission::Postauth(mut body) => {
            body.org_node_id = Some(node);
            Admission::Postauth(body)
        }
        other => other,
    }
}

fn guest(context: &Context, sequence: u64, tenant: Uuid, method: &str, revision: &str) -> Admission {
    Admission::Guest(Guest {
        context_id: context.context_id,
        sequence,
        closed_through: 0,
        policy_revision: revision.to_owned(),
        timeout_ms: 5000,
        method: method.to_owned(),
        surface: Surface::App,
        path: "/api/orders".to_owned(),
        tenant_id: tenant,
    })
}

fn is_unavailable(answer: Result<Decision, Refusal>, reason: Unavailable) {
    match answer {
        Err(Refusal::Unavailable(found)) => assert_eq!(found, reason),
        other => panic!("expected {reason}, got {other:?}"),
    }
}

#[sqlx::test(migrations = false)]
async fn migrate_and_serve_need_no_clock_provider(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    recovery::pass(&f.db).await.unwrap();
    let (exit, out) = f.check().await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains("clock provider: missing"), "{out}");
    assert!(out.contains("authority: not installed"), "{out}");
    match ledger::create_context(&f.db, Uuid::now_v7(), GENERATION).await {
        Err(Refusal::Unavailable(Unavailable::NoAuthority)) => {}
        other => panic!("{other:?}"),
    }
}

#[sqlx::test(migrations = false)]
async fn install_is_idempotent_and_needs_the_provider(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    assert_eq!(f.install().await.0, Exit::Failed);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_install_marker").await, 0);
    clock_provider(&f.tdb).await;
    assert_eq!(f.install().await.0, Exit::Ok);
    let epoch = f.scalar_i64("SELECT last_tick FROM rate_authority").await;
    f.advance(SEC).await;
    assert_eq!(f.install().await.0, Exit::Ok);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_authority").await, 1);
    assert_eq!(f.scalar_i64("SELECT last_tick FROM rate_authority").await, epoch);
    assert_eq!(f.check().await.0, Exit::Ok);
}

#[sqlx::test(migrations = false)]
async fn install_refuses_lost_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.sql("DELETE FROM rate_authority").await;
    let (exit, out) = f.install().await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains("lost history"), "{out}");
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_authority").await, 0);
}

#[sqlx::test(migrations = false)]
async fn install_ignores_the_setting_as_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    clock_provider(&f.tdb).await;
    f.platform_value("edge.rate-limit.authority-installed", &json!(true))
        .await;
    assert_eq!(f.install().await.0, Exit::Ok);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_authority").await, 1);
}

#[sqlx::test(migrations = false)]
async fn install_reasserts_a_false_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.platform_value("edge.rate-limit.authority-installed", &json!(false))
        .await;
    assert_eq!(f.check().await.0, Exit::Failed);
    assert_eq!(f.install().await.0, Exit::Ok);
    assert_eq!(f.check().await.0, Exit::Ok);
}

#[sqlx::test(migrations = false)]
async fn check_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    f.check().await;
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_install_marker").await, 0);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_authority").await, 0);
}

#[sqlx::test(migrations = false)]
async fn check_lists_finite_values_as_closing_with_no_authority(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    let (exit, out) = f.check().await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains("finite: quota.api-calls-per-day at tenant"), "{out}");
    assert!(out.contains("answer 503"), "{out}");
}

#[sqlx::test(migrations = false)]
async fn check_lists_stored_nulls_and_warns_on_an_inert_share(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &Value::Null).await;
    f.platform_value("edge.rate-limit.user-share", &json!(0.5)).await;
    let (exit, out) = f.check().await;
    assert_eq!(exit, Exit::Ok, "a listing never changes the exit");
    assert!(out.contains("stored null: quota.api-calls-per-day"), "{out}");
    assert!(out.contains("inert: edge.rate-limit.user-share"), "{out}");
}

#[sqlx::test(migrations = false)]
async fn check_lists_a_lone_guest_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.guest-api-calls-per-day", &json!(10))
        .await;
    let (_, out) = f.check().await;
    assert!(out.contains("closed to guests"), "{out}");
}

#[sqlx::test(migrations = false)]
async fn clear_needs_only_the_database_and_broadcasts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    f.platform_value("quota.api-calls-per-day", &json!(100)).await;
    let before = f.scalar_i64("SELECT count(*) FROM platform_outbox").await;
    assert_eq!(
        f.clear("quota.api-calls-per-day", ClearScope::Platform).await.0,
        Exit::Ok
    );
    assert_eq!(f.scalar_i64("SELECT count(*) FROM platform_outbox").await, before + 1);
    assert_eq!(
        f.scalar_i64(
            "SELECT count(*) FROM setting_platform_value WHERE key = 'quota.api-calls-per-day' \
             AND scope = 'platform' AND value = 'null'::jsonb AND updated_by IS NULL"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = false)]
async fn clear_exits_1_after_committing_when_a_narrower_value_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    f.platform_value("quota.api-calls-per-day", &json!(100)).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(5)).await;
    let (exit, out) = f.clear("quota.api-calls-per-day", ClearScope::Platform).await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains("still finite"), "{out}");
    assert_eq!(
        f.scalar_i64(
            "SELECT count(*) FROM setting_platform_value WHERE key = 'quota.api-calls-per-day' \
             AND scope = 'platform' AND value = 'null'::jsonb"
        )
        .await,
        1,
        "the write committed"
    );
    f.clear("quota.api-calls-per-day", ClearScope::Tenant(f.tenant)).await;
    assert_eq!(
        f.clear("quota.api-calls-per-day", ClearScope::Platform).await.0,
        Exit::Ok
    );
}

#[sqlx::test(migrations = false)]
async fn clear_refuses_a_scope_the_key_lacks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    let tier = ClearScope::Tier("FREE".to_owned());
    assert_eq!(f.clear("edge.rate-limit.user-share", tier).await.0, Exit::Refused);
    assert_eq!(
        f.clear("edge.rate-limit.ip-path-budgets", ClearScope::Tenant(f.tenant))
            .await
            .0,
        Exit::Refused
    );
    assert_eq!(f.clear("edge.robots-txt", ClearScope::Platform).await.0, Exit::Refused);
    assert_eq!(
        f.clear("quota.guest-records-per-day", ClearScope::Platform).await.0,
        Exit::Refused
    );
}

#[sqlx::test(migrations = false)]
async fn clear_closes_guests_and_needs_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    f.tenant_value(f.tenant, "quota.guest-records-per-day", &json!(5)).await;
    let scope = ClearScope::Tenant(f.tenant);
    assert_eq!(f.clear("quota.guest-records-per-day", scope).await.0, Exit::Ok);
    assert_eq!(
        f.scalar_i64(
            "SELECT count(*) FROM setting_value WHERE key = 'quota.guest-records-per-day' AND value = 'null'::jsonb"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = false)]
async fn lost_create_reply_returns_the_same_context(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let incarnation = Uuid::now_v7();
    let first = ledger::create_context(&f.db, incarnation, GENERATION).await.unwrap();
    let second = ledger::create_context(&f.db, incarnation, GENERATION).await.unwrap();
    assert_eq!(first, second);
}

#[sqlx::test(migrations = false)]
async fn same_id_ambiguous_commit_debits_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    let body = postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision);
    let first = f.admit(&body).await.unwrap();
    let second = f.admit(&body).await.unwrap();
    assert_eq!(first, second, "the duplicate returns the durable receipt");
    assert_eq!(first.decision, Verdict::Allow);
    assert_eq!(first.remaining, Some(9));
    let third = postauth(&context, 2, f.tenant, Uuid::now_v7(), &revision);
    assert_eq!(f.admit(&third).await.unwrap().remaining, Some(8), "one debit, not two");
}

#[sqlx::test(migrations = false)]
async fn another_fingerprint_on_a_sequence_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    f.admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    let other = postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision);
    assert!(matches!(f.admit(&other).await, Err(Refusal::Invalid(_))));
}

#[sqlx::test(migrations = false)]
async fn a_closed_sequence_is_refused_after_its_receipt_is_collected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    let body = postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision);
    f.admit(&body).await.unwrap();
    let close = CloseThrough {
        kind: CloseThroughKind::Kind,
        context_id: context.context_id,
        realm: body.realm(),
        closed_through: 1,
    };
    ledger::close_through(&f.db, &f.tenants, &close).await.unwrap();
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_receipt").await, 0);
    assert!(
        matches!(f.admit(&body).await, Err(Refusal::Invalid(_))),
        "absence is not a new charge"
    );
}

#[sqlx::test(migrations = false)]
async fn expired_context_gc_replay_cannot_debit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    let body = postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision);
    f.admit(&body).await.unwrap();
    f.advance(61 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_receipt").await,
        0,
        "collected"
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_context WHERE state = 'FENCED'")
            .await,
        1,
        "the tombstone stays"
    );
    is_unavailable(f.admit(&body).await, Unavailable::Context);
}

#[sqlx::test(migrations = false)]
async fn jwt_pat_same_uuid_and_atomic_two_budget_commit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    f.tenant_value(f.tenant, "edge.rate-limit.user-share", &json!(0.5))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), json!(0.5));
    let context = f.context().await;
    let (hot, calm) = (Uuid::now_v7(), Uuid::now_v7());
    let mut sequence = 0;
    let mut denied = None;
    for _ in 0..40 {
        sequence += 1;
        let decision = f
            .admit(&postauth(&context, sequence, f.tenant, hot, &revision))
            .await
            .unwrap();
        if decision.decision == Verdict::Deny {
            denied = Some(decision);
            break;
        }
    }
    let denied = denied.expect("the user's share ends before the tenant's burst");
    assert_eq!(denied.limiting_key, LimitingKey::User);
    assert_eq!(sequence, 6, "half of a burst of 10, then a denial");
    let tenant_tat_before = f
        .scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
        .await;
    sequence += 1;
    f.admit(&postauth(&context, sequence, f.tenant, hot, &revision))
        .await
        .unwrap();
    let tenant_tat_after = f
        .scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
        .await;
    assert_eq!(
        tenant_tat_before, tenant_tat_after,
        "a denied user spends no tenant credit"
    );
    sequence += 1;
    let calm = f
        .admit(&postauth(&context, sequence, f.tenant, calm, &revision))
        .await
        .unwrap();
    assert_eq!(calm.decision, Verdict::Allow);
}

#[sqlx::test(migrations = false)]
async fn another_tenant_is_independent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1)).await;
    f.tenant_value(f.other, "quota.api-calls-per-day", &json!(1)).await;
    let context = f.context().await;
    let user = Uuid::now_v7();
    let one = tenant_revision(f.tenant, json!(1), Value::Null);
    let two = tenant_revision(f.other, json!(1), Value::Null);
    assert_eq!(
        f.admit(&postauth(&context, 1, f.tenant, user, &one))
            .await
            .unwrap()
            .decision,
        Verdict::Allow
    );
    assert_eq!(
        f.admit(&postauth(&context, 2, f.tenant, user, &one))
            .await
            .unwrap()
            .decision,
        Verdict::Deny
    );
    assert_eq!(
        f.admit(&postauth(&context, 1, f.other, user, &two))
            .await
            .unwrap()
            .decision,
        Verdict::Allow
    );
}

#[sqlx::test(migrations = false)]
async fn a_stale_revision_is_503_and_debits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    let context = f.context().await;
    is_unavailable(
        f.admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), "stale")).await,
        Unavailable::Stale,
    );
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 0);
}

#[sqlx::test(migrations = false)]
async fn finite_null_finite_keeps_debt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1)).await;
    let revision = tenant_revision(f.tenant, json!(1), Value::Null);
    let context = f.context().await;
    let user = Uuid::now_v7();
    assert_eq!(
        f.admit(&postauth(&context, 1, f.tenant, user, &revision))
            .await
            .unwrap()
            .decision,
        Verdict::Allow
    );
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &Value::Null).await;
    is_unavailable(
        f.admit(&postauth(&context, 2, f.tenant, user, &revision)).await,
        Unavailable::Stale,
    );
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1)).await;
    let decision = f
        .admit(&postauth(&context, 3, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Deny, "toggling a limit cannot erase debt");
}

#[sqlx::test(migrations = false)]
async fn rejected_hammering_does_not_extend_gcra_wait(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1)).await;
    let revision = tenant_revision(f.tenant, json!(1), Value::Null);
    let context = f.context().await;
    let user = Uuid::now_v7();
    f.admit(&postauth(&context, 1, f.tenant, user, &revision))
        .await
        .unwrap();
    let first = f
        .admit(&postauth(&context, 2, f.tenant, user, &revision))
        .await
        .unwrap();
    let tat = f
        .scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
        .await;
    for sequence in 3..10 {
        f.admit(&postauth(&context, sequence, f.tenant, user, &revision))
            .await
            .unwrap();
    }
    assert_eq!(
        f.scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
            .await,
        tat
    );
    let last = f
        .admit(&postauth(&context, 10, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(first.retry_after_ms, last.retry_after_ms);
}

#[sqlx::test(migrations = false)]
async fn a_budget_of_zero_answers_with_no_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(0)).await;
    let revision = tenant_revision(f.tenant, json!(0), Value::Null);
    let context = f.context().await;
    let decision = f
        .admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Deny);
    assert_eq!((decision.burst, decision.retry_after_ms), (Some(0), None));
}

fn guest_revision(tenant: Uuid, calls: u64, records: u64) -> String {
    GuestPolicy::read(tenant, &json!(calls), &json!(records), &json!(3600))
        .unwrap()
        .revision()
}

async fn open_guests(f: &Fixture, calls: u64, records: u64) -> String {
    f.tenant_value(f.tenant, "quota.guest-api-calls-per-day", &json!(calls))
        .await;
    f.tenant_value(f.tenant, "quota.guest-records-per-day", &json!(records))
        .await;
    guest_revision(f.tenant, calls, records)
}

#[sqlx::test(migrations = false)]
async fn create_debits_both_guest_keys_and_read_debits_calls_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100, 100).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 1);
    f.admit(&guest(&context, 2, f.tenant, "POST", &revision)).await.unwrap();
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 2);
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head WHERE key_kind IN ('tenant', 'user')")
            .await,
        0,
        "a guest never spends the tenant key"
    );
}

#[sqlx::test(migrations = false)]
async fn a_denied_guest_records_spends_no_guest_calls(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100_000, 1).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "POST", &revision)).await.unwrap();
    let tat = f
        .scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'guest-calls'")
        .await;
    let denied = f.admit(&guest(&context, 2, f.tenant, "POST", &revision)).await.unwrap();
    assert_eq!(denied.limiting_key, LimitingKey::GuestRecords);
    assert_eq!(
        f.scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'guest-calls'")
            .await,
        tat
    );
}

#[sqlx::test(migrations = false)]
async fn guest_rows_run_in_the_target_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100, 100).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    let mut admin = f.tdb.admin().await;
    let owner: Uuid = sqlx::query_scalar("SELECT tenant_id FROM rate_tenant_head")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(owner, f.tenant);
}

#[sqlx::test(migrations = false)]
async fn stale_finite_view_after_a_clear_is_503_never_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100, 100).await;
    f.clear("quota.guest-records-per-day", ClearScope::Tenant(f.tenant))
        .await;
    let context = f.context().await;
    is_unavailable(
        f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await,
        Unavailable::Stale,
    );
}

fn ip_policy_revision() -> String {
    IpPolicy::read(&json!([]), &json!([]), &Value::Null, &json!(1), &json!(10))
        .unwrap()
        .revision()
}

fn pat_preauth(context: &Context, sequence: u64, revision: &str) -> Admission {
    Admission::Preauth(Preauth {
        context_id: context.context_id,
        sequence,
        closed_through: 0,
        policy_revision: revision.to_owned(),
        timeout_ms: 5000,
        method: "GET".to_owned(),
        surface: Surface::App,
        path: "/api/orders".to_owned(),
        origin_path: "/acme/api/orders".to_owned(),
        client_ip: "203.0.113.9".to_owned(),
        login_get: false,
        pat_lookup: true,
        url_client: false,
    })
}

#[sqlx::test(migrations = false)]
async fn ip_rows_are_platform_infrastructure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.platform_value("edge.rate-limit.pat-lookup-per-minute", &json!(1))
        .await;
    // The revision below is of no path rules; the seeded default holds kn-dev spec p8/07 C8's
    // URL-client rule, so the test names its own rules as the other preauth tests do.
    f.platform_value("edge.rate-limit.ip-path-budgets", &json!([])).await;
    let revision = ip_policy_revision();
    let context = f.context().await;
    let first = f.admit(&pat_preauth(&context, 1, &revision)).await.unwrap();
    assert_eq!(first.decision, Verdict::Allow);
    let second = f.admit(&pat_preauth(&context, 2, &revision)).await.unwrap();
    assert_eq!(
        (second.decision, second.limiting_key),
        (Verdict::Deny, LimitingKey::PatIp)
    );
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_ip_head").await, 1);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 0);
}

#[sqlx::test(migrations = false)]
async fn a_login_get_cannot_be_a_pat_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let context = f.context().await;
    let mut body = pat_preauth(&context, 1, "r");
    if let Admission::Preauth(preauth) = &mut body {
        preauth.login_get = true;
    }
    assert!(matches!(f.admit(&body).await, Err(Refusal::Invalid(_))));
}

async fn state(f: &Fixture) -> String {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT state FROM rate_authority")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn guest_open(f: &Fixture) -> bool {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT guest_open FROM rate_authority")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn clock_epoch_unknown_history_closes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    let revision = tenant_revision(f.tenant, json!(100), Value::Null);
    let context = f.context().await;
    let body = postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision);
    f.admit(&body).await.unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 5")
        .await;
    is_unavailable(
        f.admit(&postauth(&context, 2, f.tenant, Uuid::now_v7(), &revision))
            .await,
        Unavailable::Clock,
    );
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "RECOVERING");
    is_unavailable(
        f.admit(&postauth(&context, 3, f.tenant, Uuid::now_v7(), &revision))
            .await,
        Unavailable::Recovering,
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_context WHERE state = 'LIVE'")
            .await,
        0
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head WHERE key_kind = 'tenant'")
            .await,
        1,
        "debt stays"
    );
}

#[sqlx::test(migrations = false)]
async fn epoch_change_is_detected_with_no_finite_traffic(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.sql("UPDATE kn_infra.test_clock SET tick = tick - 1").await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "RECOVERING", "a clock going back is a fault");
}

#[sqlx::test(migrations = false)]
async fn power_recovery_waits_proved_max_debt_then_reopens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(864)).await;
    f.tenant_value(f.tenant, "edge.rate-limit.burst-seconds", &json!(300))
        .await;
    let revision = tenant_revision_with(f.tenant, json!(864), Value::Null, 300);
    let context = f.context().await;
    for sequence in 1..=2 {
        f.admit(&postauth(&context, sequence, f.tenant, Uuid::now_v7(), &revision))
            .await
            .unwrap();
    }
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    let horizon = f.scalar_i64("SELECT member_horizon_ns FROM rate_authority").await;
    assert_eq!(horizon, 200 * SEC, "two debits at 100 s each, no credit across the gap");
    f.advance(199 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "RECOVERING", "not yet");
    f.advance(2 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE");
    let fresh = f.context().await;
    let decision = f
        .admit(&postauth(&fresh, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Allow);
    is_unavailable(
        f.admit(&postauth(&context, 9, f.tenant, Uuid::now_v7(), &revision))
            .await,
        Unavailable::Context,
    );
}

#[sqlx::test(migrations = false)]
async fn second_clock_loss_restarts_drain(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(864)).await;
    let revision = tenant_revision(f.tenant, json!(864), Value::Null);
    let context = f.context().await;
    f.admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    f.advance(90 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-3', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        f.scalar_i64("SELECT member_horizon_ns FROM rate_authority").await,
        100 * SEC,
        "H is kept"
    );
    f.advance(20 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        state(&f).await,
        "RECOVERING",
        "no credit for the 90 s before the second loss"
    );
}

#[sqlx::test(migrations = false)]
async fn guest_debt_does_not_hold_member_paths_closed_in_recovery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    for sequence in 1..=3 {
        f.admit(&guest(&context, sequence, f.tenant, "GET", &revision))
            .await
            .unwrap();
    }
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        f.scalar_i64("SELECT guest_horizon_ns FROM rate_authority").await,
        300 * SEC
    );
    assert_eq!(f.scalar_i64("SELECT member_horizon_ns FROM rate_authority").await, 0);
    f.advance(6 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE", "members reopen on H and D alone");
    assert!(!guest_open(&f).await);
    let fresh = f.context().await;
    is_unavailable(
        f.admit(&guest(&fresh, 1, f.tenant, "GET", &revision)).await,
        Unavailable::Recovering,
    );
}

#[sqlx::test(migrations = false)]
async fn guests_stay_503_until_their_own_debt_drains(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    f.advance(6 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert!(!guest_open(&f).await);
    f.advance(95 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert!(guest_open(&f).await);
    let fresh = f.context().await;
    let decision = f.admit(&guest(&fresh, 1, f.tenant, "GET", &revision)).await.unwrap();
    assert_eq!(decision.decision, Verdict::Allow);
}

#[sqlx::test(migrations = false)]
async fn a_clock_fault_in_the_guest_stage_keeps_hg(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    f.advance(6 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE");
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-3', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        f.scalar_i64("SELECT guest_horizon_ns FROM rate_authority").await,
        100 * SEC
    );
}

#[sqlx::test(migrations = false)]
async fn an_undischarged_guest_head_is_not_collected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    f.advance(6 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE");
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 1);
}

#[sqlx::test(migrations = false)]
async fn known_clock_restarts_do_not_take_exception(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.advance(SEC).await;
    recovery::pass(&f.db).await.unwrap();
    f.advance(SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE");
}

#[sqlx::test(migrations = false)]
async fn a_budget_of_zero_answers_429_with_no_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100, 0).await;
    let context = f.context().await;
    let read = f.admit(&guest(&context, 1, f.tenant, "GET", &revision)).await.unwrap();
    assert_eq!(read.decision, Verdict::Allow, "a zero record budget still serves reads");
    for sequence in 2..4 {
        let create = f
            .admit(&guest(&context, sequence, f.tenant, "POST", &revision))
            .await
            .unwrap();
        assert_eq!(create.decision, Verdict::Deny);
        assert_eq!(create.limiting_key, LimitingKey::GuestRecords);
        assert_eq!(
            (create.burst, create.retry_after_ms),
            (Some(0), None),
            "nothing refills"
        );
    }
}

#[sqlx::test(migrations = false)]
async fn a_failed_create_spends_the_record_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100_000, 1).await;
    let context = f.context().await;
    let first = guest(&context, 1, f.tenant, "POST", &revision);
    assert_eq!(f.admit(&first).await.unwrap().decision, Verdict::Allow);
    // The create fails upstream; the edge only closes the sequence, and nothing is refunded.
    let close = CloseThrough {
        kind: CloseThroughKind::Kind,
        context_id: context.context_id,
        realm: first.realm(),
        closed_through: 1,
    };
    ledger::close_through(&f.db, &f.tenants, &close).await.unwrap();
    let second = f.admit(&guest(&context, 2, f.tenant, "POST", &revision)).await.unwrap();
    assert_eq!(
        (second.decision, second.limiting_key),
        (Verdict::Deny, LimitingKey::GuestRecords)
    );
}

#[sqlx::test(migrations = false)]
async fn core_derives_guest_keys_from_the_method_and_refuses_a_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 100_000, 100_000).await;
    let context = f.context().await;
    let kinds = || f.scalar_i64("SELECT count(DISTINCT key_kind) FROM rate_tenant_head");
    for (sequence, method) in (1..).zip(["GET", "HEAD", "PUT", "PATCH", "DELETE", "OPTIONS"]) {
        f.admit(&guest(&context, sequence, f.tenant, method, &revision))
            .await
            .unwrap();
        assert_eq!(kinds().await, 1, "{method} spends guest-calls only");
    }
    f.admit(&guest(&context, 7, f.tenant, "POST", &revision)).await.unwrap();
    assert_eq!(kinds().await, 2, "a POST is a create attempt");
    // The body names no key and no user: a guest request with one is not a guest request.
    let mut body = serde_json::to_value(guest(&context, 8, f.tenant, "GET", &revision)).unwrap();
    body["userId"] = json!(Uuid::now_v7());
    assert!(serde_json::from_value::<Admission>(body).is_err());
}

fn ip_revision(rules: Value, exempt: Value, login: Value, pat: Value) -> String {
    IpPolicy::read(&rules, &exempt, &login, &pat, &json!(10))
        .unwrap()
        .revision()
}

fn preauth_from(context: &Context, sequence: u64, revision: &str, path: &str, client: &str) -> Admission {
    Admission::Preauth(Preauth {
        context_id: context.context_id,
        sequence,
        closed_through: 0,
        policy_revision: revision.to_owned(),
        timeout_ms: 5000,
        method: "GET".to_owned(),
        surface: Surface::App,
        path: path.to_owned(),
        origin_path: format!("/acme{path}"),
        client_ip: client.to_owned(),
        login_get: false,
        pat_lookup: false,
        url_client: false,
    })
}

fn with_pat(mut body: Admission) -> Admission {
    if let Admission::Preauth(preauth) = &mut body {
        preauth.pat_lookup = true;
    }
    body
}

/// A change that turns one admission body into another request shape.
type Shape = fn(Admission) -> Admission;

fn login_page(mut body: Admission) -> Admission {
    if let Admission::Preauth(preauth) = &mut body {
        preauth.surface = Surface::Issuer;
        preauth.path = "/login".to_owned();
        preauth.origin_path = "/acme/login".to_owned();
        preauth.login_get = true;
    }
    body
}

async fn ip_kinds(f: &Fixture) -> Vec<String> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT key_kind FROM rate_ip_head ORDER BY key_kind")
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn core_recomputes_exemption_from_the_trusted_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let rules = json!([{"surface": "app", "pathPrefix": "/api", "requestsPerMinute": 60, "burst": 10}]);
    let exempt = json!(["203.0.113.0/24"]);
    f.platform_value("edge.rate-limit.ip-path-budgets", &rules).await;
    f.platform_value("edge.rate-limit.exempt-cidrs", &exempt).await;
    f.platform_value("edge.rate-limit.pat-lookup-per-minute", &json!(5))
        .await;
    let revision = ip_revision(rules, exempt, Value::Null, json!(5));
    let context = f.context().await;
    // An exempt address with nothing but the generic key has no key here: a bundle the edge
    // should have omitted is stale, never a debit.
    is_unavailable(
        f.admit(&preauth_from(&context, 1, &revision, "/api/orders", "203.0.113.9"))
            .await,
        Unavailable::Stale,
    );
    assert!(ip_kinds(&f).await.is_empty());
    let pat = with_pat(preauth_from(&context, 2, &revision, "/api/orders", "203.0.113.9"));
    assert_eq!(f.admit(&pat).await.unwrap().decision, Verdict::Allow);
    assert_eq!(ip_kinds(&f).await, ["pat-ip"], "the PAT key is never exempt");
    let other = preauth_from(&context, 3, &revision, "/api/orders", "198.51.100.1");
    assert_eq!(f.admit(&other).await.unwrap().decision, Verdict::Allow);
    assert_eq!(ip_kinds(&f).await, ["generic-ip", "pat-ip"]);
}

#[sqlx::test(migrations = false)]
async fn ip_other_prefix_and_other_ip(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let rules = json!([
        {"surface": "app", "pathPrefix": "/a", "requestsPerMinute": 1, "burst": 1},
        {"surface": "app", "pathPrefix": "/b", "requestsPerMinute": 1, "burst": 1},
    ]);
    f.platform_value("edge.rate-limit.ip-path-budgets", &rules).await;
    let revision = ip_revision(rules, json!([]), Value::Null, Value::Null);
    let context = f.context().await;
    for (sequence, path, client, expected, why) in [
        (1, "/a/x", "192.0.2.1", Verdict::Allow, "the first"),
        (2, "/a/y", "192.0.2.1", Verdict::Deny, "one key per prefix"),
        (3, "/b", "192.0.2.1", Verdict::Allow, "another prefix"),
        (4, "/a", "192.0.2.2", Verdict::Allow, "another address"),
        (5, "/ab", "192.0.2.1", Verdict::Allow, "a sibling is no match"),
    ] {
        let decision = f
            .admit(&preauth_from(&context, sequence, &revision, path, client))
            .await;
        match decision {
            Ok(decision) => assert_eq!(decision.decision, expected, "{why}"),
            // `/ab` matches no rule: the bundle has no key, which Core reads as stale.
            Err(Refusal::Unavailable(Unavailable::Stale)) if path == "/ab" => {}
            other => panic!("{why}: {other:?}"),
        }
    }
}

#[sqlx::test(migrations = false)]
async fn ipv6_counts_by_its_64_on_every_ip_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let rules = json!([{"surface": "app", "pathPrefix": "/api", "requestsPerMinute": 1, "burst": 1}]);
    f.platform_value("edge.rate-limit.ip-path-budgets", &rules).await;
    f.platform_value("identity.rate-limit.login-page-per-minute", &json!(1))
        .await;
    f.platform_value("edge.rate-limit.pat-lookup-per-minute", &json!(1))
        .await;
    let revision = ip_revision(rules, json!([]), json!(1), json!(1));
    let context = f.context().await;
    let mut sequence = 0;
    let plain: Shape = |body| body;
    let shapes: [(Shape, &str, LimitingKey); 3] = [
        (plain, "/api/orders", LimitingKey::GenericIp),
        (login_page, "/login", LimitingKey::LoginIp),
        (with_pat, "/other", LimitingKey::PatIp),
    ];
    for (shape, path, key) in shapes {
        for (client, expected) in [
            ("2001:db8:0:1::1", (Verdict::Allow, LimitingKey::None)),
            ("2001:db8:0:1:ffff::2", (Verdict::Deny, key)),
            ("2001:db8:0:2::1", (Verdict::Allow, LimitingKey::None)),
        ] {
            sequence += 1;
            let decision = f
                .admit(&shape(preauth_from(&context, sequence, &revision, path, client)))
                .await
                .unwrap();
            assert_eq!(
                (decision.decision, decision.limiting_key),
                expected,
                "{key:?} from {client}"
            );
        }
    }
}

#[sqlx::test(migrations = false)]
async fn guest_burst_follows_its_own_setting_and_keeps_debt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    let mut sequence = 0;
    let mut admitted = 0;
    let denied = loop {
        sequence += 1;
        let decision = f
            .admit(&guest(&context, sequence, f.tenant, "GET", &revision))
            .await
            .unwrap();
        if decision.decision == Verdict::Deny {
            break decision;
        }
        admitted += 1;
    };
    assert_eq!(admitted, 36, "864 a day at 3600 s is a burst of 36");
    assert_eq!(denied.burst, Some(36));
    // The members' burst is another setting: the guest revision does not move.
    f.tenant_value(f.tenant, "edge.rate-limit.burst-seconds", &json!(300))
        .await;
    sequence += 1;
    let still = f
        .admit(&guest(&context, sequence, f.tenant, "GET", &revision))
        .await
        .unwrap();
    assert_eq!(still.decision, Verdict::Deny);
    // A new guest burst is a new revision, and the debt it inherits stays.
    f.tenant_value(f.tenant, "edge.rate-limit.guest-burst-seconds", &json!(100))
        .await;
    let narrower = GuestPolicy::read(f.tenant, &json!(864), &json!(864), &json!(100))
        .unwrap()
        .revision();
    sequence += 1;
    is_unavailable(
        f.admit(&guest(&context, sequence, f.tenant, "GET", &revision)).await,
        Unavailable::Stale,
    );
    sequence += 1;
    let kept = f
        .admit(&guest(&context, sequence, f.tenant, "GET", &narrower))
        .await
        .unwrap();
    assert_eq!((kept.decision, kept.burst), (Verdict::Deny, Some(1)));
}

#[sqlx::test(migrations = false)]
async fn lost_ledger_tables_leave_the_marker_and_refuse_install(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    let revision = tenant_revision(f.tenant, json!(100), Value::Null);
    let context = f.context().await;
    f.admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    f.sql(
        "TRUNCATE rate_authority, rate_context, rate_ip_realm, rate_ip_head, rate_ip_receipt, \
         rate_tenant_realm, rate_tenant_head, rate_tenant_receipt",
    )
    .await;
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_install_marker").await, 1);
    let (exit, out) = f.install().await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains("lost history"), "{out}");
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_authority").await, 0);
    assert_eq!(f.check().await.0, Exit::Failed);
}

#[sqlx::test(migrations = false)]
async fn member_exit_marker_never_discharges_a_guest_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = open_guests(&f, 864, 864).await;
    let context = f.context().await;
    for sequence in 1..=3 {
        f.admit(&guest(&context, sequence, f.tenant, "GET", &revision))
            .await
            .unwrap();
    }
    let head = "SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'guest-calls'";
    let epoch = "SELECT count(*) FROM rate_tenant_head h JOIN rate_authority a ON a.clock_epoch = h.clock_epoch";
    let tat = f.scalar_i64(head).await;
    f.sql("UPDATE kn_infra.test_clock SET boot_id = 'boot-2', tick = 0")
        .await;
    recovery::pass(&f.db).await.unwrap();
    recovery::pass(&f.db).await.unwrap();
    f.advance(6 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(state(&f).await, "ACTIVE", "members exit on a new epoch");
    for _ in 0..3 {
        f.advance(SEC).await;
        recovery::pass(&f.db).await.unwrap();
        assert!(!guest_open(&f).await);
        assert_eq!(f.scalar_i64(head).await, tat, "the guest head keeps its debt");
        assert_eq!(f.scalar_i64(epoch).await, 0, "and its old epoch");
        assert_eq!(
            f.scalar_i64("SELECT guest_horizon_ns FROM rate_authority").await,
            300 * SEC
        );
    }
    let fresh = f.context().await;
    is_unavailable(
        f.admit(&guest(&fresh, 1, f.tenant, "GET", &revision)).await,
        Unavailable::Recovering,
    );
    assert_eq!(f.scalar_i64(head).await, tat);
    f.advance(300 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert!(guest_open(&f).await, "only the guest drain discharges it");
}

async fn tier_value(f: &Fixture, code: &str, key: &str, value: &Value) {
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at) \
         SELECT $1, 'tier', t.id, $3, $4, now() FROM tier t WHERE t.code = $2 \
         ON CONFLICT (scope, tier_id, key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(Uuid::now_v7())
    .bind(code)
    .bind(key)
    .bind(value)
    .execute(&mut admin)
    .await
    .unwrap();
}

#[sqlx::test(migrations = false)]
async fn clear_tier_covers_a_tier_in_one_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    tier_value(&f, "FREE", key, &json!(100)).await;
    let context = f.context().await;
    let user = Uuid::now_v7();
    for tenant in [f.tenant, f.other] {
        let revision = tenant_revision(tenant, json!(100), Value::Null);
        let decision = f.admit(&postauth(&context, 1, tenant, user, &revision)).await.unwrap();
        assert_eq!(decision.decision, Verdict::Allow, "both tenants are on the tier");
    }
    let (exit, out) = f.clear(key, ClearScope::Tier("FREE".to_owned())).await;
    assert_eq!(exit, Exit::Ok, "{out}");
    for tenant in [f.tenant, f.other] {
        let revision = tenant_revision(tenant, json!(100), Value::Null);
        is_unavailable(
            f.admit(&postauth(&context, 2, tenant, user, &revision)).await,
            Unavailable::Stale,
        );
    }
    // A tenant's own value is narrower than the tier: the clear names it and exits 1.
    tier_value(&f, "FREE", key, &json!(100)).await;
    f.tenant_value(f.other, key, &json!(5)).await;
    let (exit, out) = f.clear(key, ClearScope::Tier("FREE".to_owned())).await;
    assert_eq!(exit, Exit::Failed);
    assert!(out.contains(&format!("tenant {}", f.other)), "{out}");
}

#[sqlx::test(migrations = false)]
async fn edge_and_core_resolve_one_effective_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    // The edge's half is kn-edge `admission::it::edge_and_core_resolve_one_effective_limit`: the
    // same chain, read through its settings view.
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    f.sql("UPDATE tenant SET edition = '' WHERE slug = 'alpha'").await;
    f.platform_value(key, &Value::Null).await;
    tier_value(&f, "PROFESSIONAL", key, &json!(86_400)).await;
    let context = f.context().await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let decision = f
        .admit(&postauth(&context, 1, f.tenant, Uuid::now_v7(), &revision))
        .await
        .unwrap();
    assert_eq!(
        decision.decision,
        Verdict::Allow,
        "a blank edition takes the default tier's value"
    );
    is_unavailable(
        f.admit(&postauth(
            &context,
            2,
            f.tenant,
            Uuid::now_v7(),
            &tenant_revision(f.tenant, Value::Null, Value::Null),
        ))
        .await,
        Unavailable::Stale,
    );
}

#[sqlx::test(migrations = false)]
async fn all_replicas_apply_new_policy_epoch_without_fresh_burst(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    f.tenant_value(f.tenant, key, &json!(1)).await;
    let old = tenant_revision(f.tenant, json!(1), Value::Null);
    let (one, two) = (f.context().await, f.context().await);
    let user = Uuid::now_v7();
    assert_eq!(
        f.admit(&postauth(&one, 1, f.tenant, user, &old))
            .await
            .unwrap()
            .decision,
        Verdict::Allow
    );
    f.tenant_value(f.tenant, key, &json!(2)).await;
    let new = tenant_revision(f.tenant, json!(2), Value::Null);
    for (context, sequence) in [(&one, 2), (&two, 1)] {
        is_unavailable(
            f.admit(&postauth(context, sequence, f.tenant, user, &old)).await,
            Unavailable::Stale,
        );
        let decision = f
            .admit(&postauth(context, sequence + 1, f.tenant, user, &new))
            .await
            .unwrap();
        assert_eq!(decision.decision, Verdict::Deny, "a new policy brings no fresh burst");
    }
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await, 1);
}

#[sqlx::test(migrations = false)]
async fn first_limit_on_a_cold_key_starts_full(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    let context = f.context().await;
    let user = Uuid::now_v7();
    is_unavailable(
        f.admit(&postauth(
            &context,
            1,
            f.tenant,
            user,
            &tenant_revision(f.tenant, Value::Null, Value::Null),
        ))
        .await,
        Unavailable::Stale,
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await,
        0,
        "no shadow debt"
    );
    f.tenant_value(f.tenant, key, &json!(86_400)).await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    for (sequence, remaining) in (2..).zip((0..10).rev()) {
        let decision = f
            .admit(&postauth(&context, sequence, f.tenant, user, &revision))
            .await
            .unwrap();
        assert_eq!(
            (decision.decision, decision.remaining),
            (Verdict::Allow, Some(remaining))
        );
    }
    let next = f
        .admit(&postauth(&context, 12, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(next.decision, Verdict::Deny, "a full burst of 10, then a wait");
}

#[sqlx::test(migrations = false)]
async fn policy_revision_race_preserves_debt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    f.tenant_value(f.tenant, key, &json!(1)).await;
    let old = tenant_revision(f.tenant, json!(1), Value::Null);
    let context = f.context().await;
    let user = Uuid::now_v7();
    f.admit(&postauth(&context, 1, f.tenant, user, &old)).await.unwrap();
    let tat = f
        .scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
        .await;
    // A settings write holds the tenant's policy guard while an admission on the old revision
    // arrives: the admission waits for the write and is judged on what committed.
    let mut writer = f.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut writer).await.unwrap();
    sqlx::query("UPDATE setting_value SET value = '2'::jsonb WHERE tenant_id = $1 AND key = $2")
        .bind(f.tenant)
        .bind(key)
        .execute(&mut writer)
        .await
        .unwrap();
    let racing = postauth(&context, 2, f.tenant, user, &old);
    let ((answer, answered), committed) =
        tokio::join!(async { (f.admit(&racing).await, std::time::Instant::now()) }, async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let committed = std::time::Instant::now();
            sqlx::query("COMMIT").execute(&mut writer).await.unwrap();
            committed
        });
    assert!(answered >= committed, "the admission waited for the write");
    is_unavailable(answer, Unavailable::Stale);
    assert_eq!(
        f.scalar_i64("SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'")
            .await,
        tat,
        "a stale admission debits nothing"
    );
    let new = tenant_revision(f.tenant, json!(2), Value::Null);
    let decision = f.admit(&postauth(&context, 3, f.tenant, user, &new)).await.unwrap();
    assert_eq!(decision.decision, Verdict::Deny, "the debt crossed the change");
}

#[sqlx::test(migrations = false)]
async fn ledger_capacity_never_evicts_debt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1)).await;
    let revision = tenant_revision(f.tenant, json!(1), Value::Null);
    let context = f.context().await;
    let user = Uuid::now_v7();
    f.admit(&postauth(&context, 1, f.tenant, user, &revision))
        .await
        .unwrap();
    let head = "SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'";
    let tat = f.scalar_i64(head).await;
    f.sql(
        "INSERT INTO rate_context (id, incarnation_id, clock_epoch, state, expires_tick) \
         SELECT gen_random_uuid(), gen_random_uuid(), a.clock_epoch, 'LIVE', 9000000000000000000 \
         FROM rate_authority a, generate_series(1, 4095)",
    )
    .await;
    match ledger::create_context(&f.db, Uuid::now_v7(), GENERATION).await {
        Err(Refusal::Unavailable(Unavailable::Capacity)) => {}
        other => panic!("{other:?}"),
    }
    f.advance(SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(f.scalar_i64(head).await, tat, "a full ledger keeps every debt");
    let decision = f
        .admit(&postauth(&context, 2, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Deny);
}

async fn spend(f: &Fixture, user: Uuid) -> Result<ledger::Spend, Refusal> {
    use core_settings::layers::TenantScopes as _;
    let tenant = TenantId::from_uuid(f.tenant).unwrap();
    let scope = f.tenants.scope(tenant).await.unwrap().unwrap();
    ledger::spend(&f.db, &scope, user, None).await
}

async fn spend_at(f: &Fixture, user: Uuid, node: Uuid) -> Result<ledger::Spend, Refusal> {
    use core_settings::layers::TenantScopes as _;
    let tenant = TenantId::from_uuid(f.tenant).unwrap();
    let scope = f.tenants.scope(tenant).await.unwrap().unwrap();
    ledger::spend(&f.db, &scope, user, Some(node)).await
}

/// Kn-dev spec p9/11 R19: a node share with no daily budget forms no key and spends nothing: an
/// unlimited tenant's run at a node is unlimited.
#[sqlx::test(migrations = false)]
async fn node_share_is_inert_without_a_daily_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, a1, _) = f.tree(f.tenant).await;
    f.node_share(f.tenant, a, &json!(0.001)).await;
    for _ in 0..3 {
        assert_eq!(
            spend_at(&f, Uuid::now_v7(), a1).await.unwrap(),
            ledger::Spend::Unlimited
        );
    }
    assert_eq!(f.head_kinds().await, Vec::<String>::new());
}

/// Kn-dev spec p9/11 R20, R21: the nearest share on the request's path makes `node:<share node>`,
/// debited beside the tenant and member keys. A's share of 0.3 of a burst of 10 is 3, shared by
/// every caller in A's subtree; B, a sibling with no share, is not capped; A1's own `null` would
/// stop the walk.
#[sqlx::test(migrations = false)]
async fn node_key_debits_with_tenant_and_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, a1, b) = f.tree(f.tenant).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    f.tenant_value(f.tenant, "edge.rate-limit.user-share", &json!(0.5))
        .await;
    f.node_share(f.tenant, a, &json!(0.3)).await;
    let revision = tenant_revision(f.tenant, json!(86_400), json!(0.5));
    let context = f.context().await;
    let mut sequence = 0;
    let mut admit = |user: Uuid, node: Uuid| {
        sequence += 1;
        postauth_at(&context, sequence, f.tenant, user, node, &revision)
    };
    // Two callers below A share A's three.
    let (one, two) = (Uuid::now_v7(), Uuid::now_v7());
    for (user, node) in [(one, a1), (two, a), (one, a1)] {
        let decision = f.admit(&admit(user, node)).await.unwrap();
        assert_eq!(decision.decision, Verdict::Allow);
    }
    let denied = f.admit(&admit(two, a1)).await.unwrap();
    assert_eq!(
        (denied.decision, denied.limiting_key),
        (Verdict::Deny, LimitingKey::Node)
    );
    // B is not in A's subtree.
    let calm = f.admit(&admit(Uuid::now_v7(), b)).await.unwrap();
    assert_eq!(calm.decision, Verdict::Allow);
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head WHERE key_kind = 'node'")
            .await,
        1,
        "one key for A's subtree"
    );
    // A null at A1 stops the walk: A1's callers are A's no more.
    f.node_share(f.tenant, a1, &Value::Null).await;
    let free = f.admit(&admit(Uuid::now_v7(), a1)).await.unwrap();
    assert_eq!(free.decision, Verdict::Allow);
}

/// Kn-dev spec p9/11 R21: the tenant, member and node keys are one bundle: one call writes all
/// three heads, and a denial on the node key debits neither of the others.
#[sqlx::test(migrations = false)]
async fn three_keys_one_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, _, _) = f.tree(f.tenant).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    f.tenant_value(f.tenant, "edge.rate-limit.user-share", &json!(0.5))
        .await;
    f.node_share(f.tenant, a, &json!(0.1)).await;
    let revision = tenant_revision(f.tenant, json!(86_400), json!(0.5));
    let context = f.context().await;
    let user = Uuid::now_v7();
    let first = f
        .admit(&postauth_at(&context, 1, f.tenant, user, a, &revision))
        .await
        .unwrap();
    assert_eq!(first.decision, Verdict::Allow);
    assert_eq!(f.head_kinds().await, ["node", "tenant", "user"]);
    let tats = "SELECT string_agg(key_kind || '=' || tat_ns, ',' ORDER BY key_kind) FROM rate_tenant_head \
                WHERE key_kind IN ('tenant', 'user')";
    let before: String = {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar(tats).fetch_one(&mut admin).await.unwrap()
    };
    let denied = f
        .admit(&postauth_at(&context, 2, f.tenant, user, a, &revision))
        .await
        .unwrap();
    assert_eq!(
        (denied.decision, denied.limiting_key),
        (Verdict::Deny, LimitingKey::Node),
        "a share of 0.1 of a burst of 10 is 1"
    );
    let after: String = {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar(tats).fetch_one(&mut admin).await.unwrap()
    };
    assert_eq!(before, after, "a denied node spends no tenant or member credit");
}

/// Kn-dev spec p9/11 R21: a guest bundle names no node, so a node share never reaches it.
#[sqlx::test(migrations = false)]
async fn guest_has_no_node_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, _, _) = f.tree(f.tenant).await;
    f.node_share(f.tenant, a, &json!(0.001)).await;
    let revision = open_guests(&f, 100, 100).await;
    let context = f.context().await;
    for sequence in 1..=3 {
        let decision = f
            .admit(&guest(&context, sequence, f.tenant, "GET", &revision))
            .await
            .unwrap();
        assert_eq!(decision.decision, Verdict::Allow);
    }
    assert_eq!(f.head_kinds().await, ["guest-calls"]);
}

/// Kn-dev spec p3/06 D5: a flow's tool call spends its actor's bundle with no edge context: one
/// unit a call, an empty key's wait, a zero budget, the share key, and the authority's states.
#[sqlx::test(migrations = false)]
async fn a_tool_call_spends_one_unit_without_a_context(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let user = Uuid::now_v7();
    assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Unlimited);
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await,
        0,
        "no head"
    );

    // One a second, ten at once.
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    for _ in 0..10 {
        assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Spent);
    }
    assert_eq!(
        spend(&f, user).await.unwrap(),
        ledger::Spend::Exhausted { retry_ms: 1000 }
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head WHERE key_kind = 'tenant'")
            .await,
        1
    );
    f.advance(SEC).await;
    assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Spent);
    assert_eq!(
        spend(&f, user).await.unwrap(),
        ledger::Spend::Exhausted { retry_ms: 1000 },
        "a denied call took nothing"
    );

    // The same bundle as the actor's request: the share is a key of its own.
    f.tenant_value(f.tenant, "edge.rate-limit.user-share", &json!(0.5))
        .await;
    f.advance(10 * SEC).await;
    assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Spent);
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_head WHERE key_kind = 'user'")
            .await,
        1
    );
    assert_eq!(
        f.scalar_i64("SELECT count(*) FROM rate_tenant_receipt").await,
        0,
        "no receipt"
    );

    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(0)).await;
    assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Zero);

    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    f.sql("UPDATE rate_authority SET state = 'RECOVERING'").await;
    assert!(matches!(
        spend(&f, user).await,
        Err(Refusal::Unavailable(Unavailable::Recovering))
    ));
}

/// D5: an unlimited budget needs no authority and no clock provider; a finite one does.
#[sqlx::test(migrations = false)]
async fn a_tool_call_needs_the_authority_only_on_a_finite_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    let user = Uuid::now_v7();
    assert_eq!(spend(&f, user).await.unwrap(), ledger::Spend::Unlimited);
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    assert!(matches!(
        spend(&f, user).await,
        Err(Refusal::Unavailable(Unavailable::NoAuthority))
    ));
}

#[sqlx::test(migrations = false)]
async fn clear_tier_names_only_tenants_on_that_tier(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let key = "quota.api-calls-per-day";
    tier_value(&f, "FREE", key, &json!(100)).await;
    // `other` is on ENTERPRISE: its own finite value does not outrank FREE's, so it is not named.
    f.sql("UPDATE tenant SET edition = 'ENTERPRISE' WHERE slug = 'beta'")
        .await;
    f.tenant_value(f.other, key, &json!(5)).await;
    let (exit, out) = f.clear(key, ClearScope::Tier("FREE".to_owned())).await;
    assert_eq!(exit, Exit::Ok, "{out}");
    assert!(!out.contains(&f.other.to_string()), "{out}");
    // An edition no tier has falls back to `tenancy.default-tier`, PROFESSIONAL.
    f.sql("UPDATE tenant SET edition = 'NO-SUCH-TIER' WHERE slug = 'beta'")
        .await;
    let (exit, out) = f.clear(key, ClearScope::Tier("FREE".to_owned())).await;
    assert_eq!(exit, Exit::Ok, "{out}");
    let (exit, out) = f.clear(key, ClearScope::Tier("PROFESSIONAL".to_owned())).await;
    assert_eq!(exit, Exit::Failed, "{out}");
    assert!(out.contains(&format!("tenant {}", f.other)), "{out}");
    // A stored null below the tier is not in force.
    f.tenant_value(f.other, key, &Value::Null).await;
    let (exit, out) = f.clear(key, ClearScope::Tier("PROFESSIONAL".to_owned())).await;
    assert_eq!(exit, Exit::Ok, "{out}");
}

#[sqlx::test(migrations = false)]
async fn clear_at_tenant_scope_writes_its_record_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = crate::records_it::provisioned(pool, connect).await;
    let (tenant, _) = crate::records_it::provisioned_tenant(&tdb).await;
    let db = tdb.db();
    let tenants = TenantTable::new(db.clone());
    let key = "quota.api-calls-per-day";
    let versions = async || -> Vec<(i32, String, String, Option<Uuid>, Value)> {
        let mut admin = tdb.admin().await;
        sqlx::query_as(
            "SELECT r.version_number, r.change_type, r.change_source, r.changed_by, r.snapshot \
             FROM record_version r JOIN collection c ON c.id = r.collection_id \
             JOIN setting_value v ON v.id = r.record_id \
             WHERE c.name = 'setting-values' AND r.tenant_id = $1 AND v.key = $2 ORDER BY r.version_number",
        )
        .bind(tenant.as_uuid())
        .bind(key)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    };
    let clear = async || {
        let mut out = Vec::new();
        operator::clear(&db, &tenants, key, &ClearScope::Tenant(tenant.as_uuid()), &mut out)
            .await
            .unwrap()
    };

    assert_eq!(clear().await, Exit::Ok);
    let first = versions().await;
    assert_eq!(first.len(), 1, "{first:?}");
    let (number, change, source, by, snapshot) = &first[0];
    assert_eq!(
        (*number, change.as_str(), source.as_str(), *by),
        (1, "CREATED", "SYSTEM", None)
    );
    assert_eq!(snapshot["value"], Value::Null, "{snapshot}");

    // A rerun that changes nothing writes no version.
    assert_eq!(clear().await, Exit::Ok);
    assert_eq!(versions().await.len(), 1);

    // A finite value cleared again is version 2, an update of `value`.
    let mut admin = tdb.admin().await;
    sqlx::query("UPDATE setting_value SET value = '7'::jsonb WHERE tenant_id = $1 AND key = $2")
        .bind(tenant.as_uuid())
        .bind(key)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(clear().await, Exit::Ok);
    let all = versions().await;
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(
        (all[1].0, all[1].1.as_str(), all[1].2.as_str()),
        (2, "UPDATED", "SYSTEM")
    );
}

async fn capacity_used(f: &Fixture, kind: &str) -> i64 {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT sum(used)::bigint FROM rate_capacity WHERE kind = $1")
        .bind(kind)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn count(f: &Fixture, statement: &'static str, tenant: Uuid) -> i64 {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar(statement)
        .bind(tenant)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn a_full_head_cap_is_503_and_evicts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.platform_value(operator::MAX_HEADS, &json!(16)).await;
    let key = "quota.api-calls-per-day";
    f.tenant_value(f.tenant, key, &json!(2)).await;
    f.tenant_value(f.other, key, &json!(2)).await;
    let context = f.context().await;
    let user = Uuid::now_v7();
    let revision = tenant_revision(f.tenant, json!(2), Value::Null);
    let decision = f
        .admit(&postauth(&context, 1, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Allow);
    assert_eq!(capacity_used(&f, ledger::HEADS).await, 1, "one head, one unit");

    // Every stripe full: a cold key answers 503 and leaves no head, realm or receipt behind.
    f.sql("UPDATE rate_capacity SET used = 1 WHERE kind = 'heads'").await;
    let other = tenant_revision(f.other, json!(2), Value::Null);
    is_unavailable(
        f.admit(&postauth(&context, 1, f.other, user, &other)).await,
        Unavailable::Capacity,
    );
    let heads = "SELECT count(*) FROM rate_tenant_head WHERE tenant_id = $1";
    assert_eq!(count(&f, heads, f.other).await, 0);
    let realms = "SELECT count(*) FROM rate_tenant_realm WHERE tenant_id = $1";
    assert_eq!(
        count(&f, realms, f.other).await,
        0,
        "the realm's slots went back with it"
    );
    assert_eq!(capacity_used(&f, ledger::HEADS).await, 16);

    // A key that has its head is answered from it: its debt was not evicted (burst 1).
    let decision = f
        .admit(&postauth(&context, 2, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Deny, "nothing was evicted");

    // Once refilled and idle, the pass collects the head and gives its unit back.
    f.advance(3 * 86_400 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(count(&f, heads, f.tenant).await, 0);
    assert_eq!(capacity_used(&f, ledger::HEADS).await, 15);
}

#[sqlx::test(migrations = false)]
async fn a_full_receipt_slot_cap_is_503_for_a_new_realm_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // 65536 slots: one realm's window in each of the 16 stripes.
    f.platform_value(operator::MAX_RECEIPT_SLOTS, &json!(65536)).await;
    // A burst above one (100000 a day over 10 burst seconds is 11), so the realm's second call passes.
    let key = "quota.api-calls-per-day";
    f.tenant_value(f.tenant, key, &json!(100_000)).await;
    f.tenant_value(f.other, key, &json!(100_000)).await;
    let context = f.context().await;
    let user = Uuid::now_v7();
    let revision = tenant_revision(f.tenant, json!(100_000), Value::Null);
    f.admit(&postauth(&context, 1, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(capacity_used(&f, ledger::RECEIPT_SLOTS).await, ledger::WINDOW_SLOTS);

    f.sql("UPDATE rate_capacity SET used = 4096 WHERE kind = 'receipt-slots'")
        .await;
    let other = tenant_revision(f.other, json!(100_000), Value::Null);
    is_unavailable(
        f.admit(&postauth(&context, 1, f.other, user, &other)).await,
        Unavailable::Capacity,
    );
    let decision = f
        .admit(&postauth(&context, 2, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(decision.decision, Verdict::Allow, "a started realm keeps its window");

    // The context expires and is fenced; the pass collects its realm and gives the window back.
    f.advance(61 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    let realms = "SELECT count(*) FROM rate_tenant_realm WHERE tenant_id = $1";
    assert_eq!(count(&f, realms, f.tenant).await, 0);
    assert_eq!(
        capacity_used(&f, ledger::RECEIPT_SLOTS).await,
        15 * ledger::WINDOW_SLOTS
    );
}

const ROTATED: &str = "2222222222222222222222222222222222222222222222222222222222222222";

#[sqlx::test(migrations = false)]
async fn tombstones_of_a_retired_credential_are_reclaimed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(100)).await;
    let revision = tenant_revision(f.tenant, json!(100), Value::Null);
    let incarnation = Uuid::now_v7();
    let old = ledger::create_context(&f.db, incarnation, GENERATION).await.unwrap();
    let user = Uuid::now_v7();
    f.admit(&postauth(&old, 1, f.tenant, user, &revision)).await.unwrap();
    let tombstones = "SELECT count(*) FROM rate_context";

    // Expired and collected, but its credential is still current: the tombstone stays.
    f.advance(61 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(f.scalar_i64(tombstones).await, 1);
    match ledger::create_context(&f.db, incarnation, GENERATION).await {
        Err(Refusal::Unavailable(Unavailable::Fenced)) => {}
        other => panic!("{other:?}"),
    }

    // The first create through a new credential retires the old one for good.
    let _new = ledger::create_context(&f.db, Uuid::now_v7(), ROTATED).await.unwrap();
    match ledger::create_context(&f.db, incarnation, GENERATION).await {
        Err(Refusal::Unavailable(Unavailable::Credential)) => {}
        other => panic!("a replayed old create: {other:?}"),
    }
    match ledger::create_context(&f.db, Uuid::now_v7(), GENERATION).await {
        Err(Refusal::Unavailable(Unavailable::Credential)) => {}
        other => panic!("the old credential creates nothing: {other:?}"),
    }
    recovery::pass(&f.db).await.unwrap();
    assert_eq!(
        f.scalar_i64(tombstones).await,
        1,
        "only the current credential's context stays"
    );

    // A replay naming the reclaimed context finds none and debits nothing.
    let head = "SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'";
    let tat = f.scalar_i64(head).await;
    is_unavailable(
        f.admit(&postauth(&old, 1, f.tenant, user, &revision)).await,
        Unavailable::Context,
    );
    assert_eq!(f.scalar_i64(head).await, tat);

    // The current credential's own tombstone is not reclaimed.
    f.advance(61 * SEC).await;
    recovery::pass(&f.db).await.unwrap();
    let state = "SELECT count(*) FROM rate_context WHERE state = 'FENCED'";
    assert_eq!(f.scalar_i64(state).await, 1);
}

/// One phase of the benchmark: every call's latency, in order of completion.
struct Measured {
    name: &'static str,
    latencies: Vec<std::time::Duration>,
    wall: std::time::Duration,
    allowed: usize,
}

impl Measured {
    fn line(&self) -> String {
        let mut sorted = self.latencies.clone();
        sorted.sort();
        let at = |q: f64| {
            let index = ((sorted.len() as f64 - 1.0) * q).round() as usize;
            sorted[index].as_secs_f64() * 1000.0
        };
        format!(
            "{:<34} calls {:>6}  allowed {:>6}  {:>7.0}/s  p50 {:>6.2} ms  p99 {:>6.2} ms  max {:>7.2} ms",
            self.name,
            sorted.len(),
            self.allowed,
            sorted.len() as f64 / self.wall.as_secs_f64(),
            at(0.5),
            at(0.99),
            sorted.last().map_or(0.0, |d| d.as_secs_f64() * 1000.0),
        )
    }
}

/// Runs `calls` admissions on each of `workers` contexts at once, each worker's sequences in
/// order with the watermark one below, as an edge closes them.
async fn measure(
    f: &Fixture,
    name: &'static str,
    workers: usize,
    calls: usize,
    body: impl Fn(&Context, usize, usize, u64) -> Admission + Send + Sync + Clone + 'static,
) -> Measured {
    let mut contexts = Vec::new();
    for _ in 0..workers {
        contexts.push(f.context().await);
    }
    let started = std::time::Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    for (worker, context) in contexts.into_iter().enumerate() {
        let db = f.db.clone();
        let tenants = f.tenants.clone();
        let body = body.clone();
        tasks.spawn(async move {
            let mut latencies = Vec::with_capacity(calls);
            let mut allowed = 0;
            for call in 0..calls {
                let sequence = u64::try_from(call).unwrap() + 1;
                let request = body(&context, worker, call, sequence);
                let one = std::time::Instant::now();
                let decision = ledger::admit(&db, &tenants, &request).await.unwrap();
                latencies.push(one.elapsed());
                allowed += usize::from(decision.decision == Verdict::Allow);
            }
            (latencies, allowed)
        });
    }
    let mut latencies = Vec::new();
    let mut allowed = 0;
    while let Some(done) = tasks.join_next().await {
        let (some, admitted) = done.unwrap();
        latencies.extend(some);
        allowed += admitted;
    }
    Measured {
        name,
        latencies,
        wall: started.elapsed(),
        allowed,
    }
}

fn closing(mut body: Admission, sequence: u64) -> Admission {
    match &mut body {
        Admission::Preauth(b) => b.closed_through = sequence - 1,
        Admission::Postauth(b) => b.closed_through = sequence - 1,
        Admission::Guest(b) => b.closed_through = sequence - 1,
    }
    body
}

/// The feasibility benchmark (spec p2/18 → Mandatory feasibility evidence, test map C5, C7): real
/// durable admissions at the maximum policy values, cold one-shot and hot keys, from many contexts
/// at once, and the ledger's bytes per head and receipt. It prints its numbers for the spec's
/// build record and asserts only the ledger's arithmetic: every cold key's first call passes, a
/// hot B1 key passes once, and no head is lost.
///
/// `cargo nextest run -p kn-core --run-ignored only -E 'test(=admission::it::maximum_rate_and_full_cardinality)' --no-capture`
#[ignore = "a benchmark: tens of thousands of durable commits"]
#[sqlx::test(migrations = false)]
async fn maximum_rate_and_full_cardinality(pool: PgPoolOptions, connect: PgConnectOptions) {
    const WORKERS: usize = 16;
    let calls: usize = std::env::var("KN_RATE_BENCH_CALLS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(2500);
    let f = Fixture::new(pool, connect).await;
    // The schema maxima: 1,000,000 a minute with a burst of one, and the PAT lookup budget.
    let rules = json!([{"surface": "app", "pathPrefix": "/api", "requestsPerMinute": 1_000_000, "burst": 1}]);
    f.platform_value("edge.rate-limit.ip-path-budgets", &rules).await;
    f.platform_value("edge.rate-limit.pat-lookup-per-minute", &json!(1_000_000))
        .await;
    let ip = ip_revision(rules, json!([]), Value::Null, json!(1_000_000));
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(1_000_000_000))
        .await;
    f.tenant_value(f.tenant, "edge.rate-limit.user-share", &json!(0.001))
        .await;
    let tenant = f.tenant;
    let member = tenant_revision(tenant, json!(1_000_000_000), json!(0.001));

    let mut results = Vec::new();
    let cold = ip.clone();
    results.push(
        measure(
            &f,
            "cold one-shot IP keys (B1)",
            WORKERS,
            calls,
            move |context, worker, call, sequence| {
                let client = format!("10.{}.{}.{}", worker, call / 250, call % 250);
                closing(preauth_from(context, sequence, &cold, "/api/x", &client), sequence)
            },
        )
        .await,
    );
    let cold_pat = ip.clone();
    results.push(
        measure(
            &f,
            "cold IP + PAT pairs (B1, 2 keys)",
            WORKERS,
            calls / 2,
            move |context, worker, call, sequence| {
                let client = format!("10.{}.{}.{}", 100 + worker, call / 250, call % 250);
                closing(
                    with_pat(preauth_from(context, sequence, &cold_pat, "/api/x", &client)),
                    sequence,
                )
            },
        )
        .await,
    );
    let hot = ip.clone();
    results.push(
        measure(
            &f,
            "one hot IP key from 16 contexts",
            WORKERS,
            calls / 5,
            move |context, _, _, sequence| {
                closing(preauth_from(context, sequence, &hot, "/api/x", "192.0.2.1"), sequence)
            },
        )
        .await,
    );
    let members = member.clone();
    results.push(
        measure(
            &f,
            "hot tenant + cold member pairs",
            WORKERS,
            calls / 2,
            move |context, _, _, sequence| {
                closing(postauth(context, sequence, tenant, Uuid::now_v7(), &members), sequence)
            },
        )
        .await,
    );

    let ip_heads = f.scalar_i64("SELECT count(*) FROM rate_ip_head").await;
    let tenant_heads = f.scalar_i64("SELECT count(*) FROM rate_tenant_head").await;
    let expected_ip = i64::try_from(WORKERS * calls + WORKERS * (calls / 2) * 2 + 1).unwrap();
    assert_eq!(ip_heads, expected_ip, "every cold key has its head");
    assert_eq!(results[0].allowed, WORKERS * calls, "every cold B1 key passes once");
    assert_eq!(results[1].allowed, WORKERS * (calls / 2));
    assert_eq!(results[2].allowed, 1, "a hot B1 key passes once on a frozen clock");
    assert_eq!(
        f.scalar_i64("SELECT sum(used)::bigint FROM rate_capacity WHERE kind = 'heads'")
            .await,
        ip_heads + tenant_heads,
        "the head cap counts every head"
    );

    f.sql("VACUUM ANALYZE rate_ip_head, rate_tenant_head, rate_ip_receipt, rate_tenant_receipt")
        .await;
    let tdb = &f.tdb;
    let size = |table: &'static str| async move {
        let mut admin = tdb.admin().await;
        let bytes: i64 = sqlx::query_scalar("SELECT pg_total_relation_size($1::regclass)")
            .bind(table)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        bytes
    };
    let ip_bytes = size("rate_ip_head").await;
    let tenant_bytes = size("rate_tenant_head").await;
    let receipts = f
        .scalar_i64("SELECT (SELECT count(*) FROM rate_ip_receipt) + (SELECT count(*) FROM rate_tenant_receipt)")
        .await;
    let receipt_bytes = size("rate_ip_receipt").await + size("rate_tenant_receipt").await;
    eprintln!("p2/18 rate admission benchmark: {WORKERS} contexts at once, durable commits");
    for result in &results {
        eprintln!("  {}", result.line());
    }
    eprintln!(
        "  heads: {ip_heads} IP in {ip_bytes} B ({} B each), {tenant_heads} tenant in {tenant_bytes} B ({} B each)",
        ip_bytes / ip_heads.max(1),
        tenant_bytes / tenant_heads.max(1)
    );
    eprintln!(
        "  receipts retained under the watermark: {receipts} in {receipt_bytes} B; at the head cap 2^25: {} GiB of heads",
        (ip_bytes / ip_heads.max(1)) * (1 << 25) / (1 << 30)
    );
}

/// Kn-dev spec p10/15 R16-R18: the app key joins the tenant's in the one call. The app's own 6 a
/// minute (a burst of one) is spent by one call; the second is denied on `app` and debits nothing;
/// another app takes the setting's default and is not held by the first's key.
#[sqlx::test(migrations = false)]
async fn app_key_shares_the_one_admission_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    f.tenant_value(f.tenant, "edge.rate-limit.app-per-minute", &json!(600))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    let apps = OneApp("kca_slow", Some(6));
    let user = Uuid::now_v7();
    let first = f
        .admit_apps(&apps, &postauth_app(&context, 1, f.tenant, user, "kca_slow", &revision))
        .await
        .unwrap();
    assert_eq!(first.decision, Verdict::Allow);
    assert_eq!(f.head_kinds().await, ["app", "tenant"], "one call wrote both heads");
    let tenant_tat = "SELECT tat_ns FROM rate_tenant_head WHERE key_kind = 'tenant'";
    let before = f.scalar_i64(tenant_tat).await;
    let denied = f
        .admit_apps(&apps, &postauth_app(&context, 2, f.tenant, user, "kca_slow", &revision))
        .await
        .unwrap();
    assert_eq!(
        (denied.decision, denied.limiting_key),
        (Verdict::Deny, LimitingKey::App)
    );
    assert_eq!(f.scalar_i64(tenant_tat).await, before, "R18: a denial debits no key");
    // R17: the setting's 600 a minute is the default of an app with no budget of its own.
    for sequence in 3..6 {
        let other = f
            .admit_apps(
                &apps,
                &postauth_app(&context, sequence, f.tenant, user, "kca_other", &revision),
            )
            .await
            .unwrap();
        assert_eq!(other.decision, Verdict::Allow, "{sequence}");
    }
    // A token that is not an app's takes no app key.
    let member = f
        .admit_apps(&apps, &postauth(&context, 6, f.tenant, user, &revision))
        .await
        .unwrap();
    assert_eq!(member.decision, Verdict::Allow);
}

/// Kn-dev spec p10/15 R16, R17: with the setting `null` no app key is formed, whatever an app's own
/// number; with a tenant budget that unlimited one still admits.
#[sqlx::test(migrations = false)]
async fn app_budget_is_off_while_the_setting_is_null(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tenant_value(f.tenant, "quota.api-calls-per-day", &json!(86_400))
        .await;
    let revision = tenant_revision(f.tenant, json!(86_400), Value::Null);
    let context = f.context().await;
    let apps = OneApp("kca_slow", Some(6));
    for sequence in 1..4 {
        let decision = f
            .admit_apps(
                &apps,
                &postauth_app(&context, sequence, f.tenant, Uuid::now_v7(), "kca_slow", &revision),
            )
            .await
            .unwrap();
        assert_eq!(decision.decision, Verdict::Allow, "{sequence}");
    }
    assert_eq!(f.head_kinds().await, ["tenant"]);
}

/// Kn-dev spec p10/15 R17: a tenant with no daily budget but an app default admits the app's key
/// alone; unlimited on both is stale, as before.
#[sqlx::test(migrations = false)]
async fn app_key_alone_on_an_unlimited_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = tenant_revision(f.tenant, Value::Null, Value::Null);
    let context = f.context().await;
    is_unavailable(
        f.admit(&postauth_app(&context, 1, f.tenant, Uuid::now_v7(), "kca_a", &revision))
            .await,
        Unavailable::Stale,
    );
    f.tenant_value(f.tenant, "edge.rate-limit.app-per-minute", &json!(6))
        .await;
    let user = Uuid::now_v7();
    let first = f
        .admit(&postauth_app(&context, 2, f.tenant, user, "kca_a", &revision))
        .await
        .unwrap();
    assert_eq!(first.decision, Verdict::Allow);
    let second = f
        .admit(&postauth_app(&context, 3, f.tenant, user, "kca_a", &revision))
        .await
        .unwrap();
    assert_eq!(
        (second.decision, second.limiting_key),
        (Verdict::Deny, LimitingKey::App)
    );
    assert_eq!(f.head_kinds().await, ["app"]);
}
