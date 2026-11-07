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
use crate::testing::migrated;

const SEC: i64 = 1_000_000_000;

struct Fixture {
    tdb: TestDatabase,
    db: Db,
    tenants: TenantTable,
    tenant: Uuid,
    other: Uuid,
}

async fn provider(tdb: &TestDatabase) {
    let mut admin = tdb.admin().await;
    for statement in [
        "CREATE SCHEMA kn_infra",
        "CREATE TABLE kn_infra.test_clock (boot_id text NOT NULL, term bigint NOT NULL, tick bigint NOT NULL, healthy boolean NOT NULL)",
        "INSERT INTO kn_infra.test_clock VALUES ('boot-1', 1, 1000000000000, true)",
        "CREATE FUNCTION kn_infra.rate_clock_sample_v1() RETURNS TABLE (abi_version integer, source_fingerprint text, \
         domain_id text, boot_id text, authority_term bigint, tick_ns bigint, resolution_ns bigint, drift_ppm bigint, \
         supported boolean, healthy boolean) LANGUAGE sql VOLATILE AS \
         $$ SELECT 1, 'test', 'domain-1', c.boot_id, c.term, c.tick, 1::bigint, 1000::bigint, true, c.healthy FROM kn_infra.test_clock c $$",
        "GRANT USAGE ON SCHEMA kn_infra TO PUBLIC",
        "GRANT SELECT ON kn_infra.test_clock TO PUBLIC",
    ] {
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }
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
        provider(&fixture.tdb).await;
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
             ON CONFLICT (tenant_id, scope, key) DO UPDATE SET value = EXCLUDED.value",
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

    async fn context(&self) -> Context {
        ledger::create_context(&self.db, Uuid::now_v7()).await.unwrap()
    }

    async fn admit(&self, body: &Admission) -> Result<Decision, Refusal> {
        ledger::admit(&self.db, &self.tenants, body).await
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
    })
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
    match ledger::create_context(&f.db, Uuid::now_v7()).await {
        Err(Refusal::Unavailable(Unavailable::NoAuthority)) => {}
        other => panic!("{other:?}"),
    }
}

#[sqlx::test(migrations = false)]
async fn install_is_idempotent_and_needs_the_provider(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::without_provider(pool, connect).await;
    assert_eq!(f.install().await.0, Exit::Failed);
    assert_eq!(f.scalar_i64("SELECT count(*) FROM rate_install_marker").await, 0);
    provider(&f.tdb).await;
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
    provider(&f.tdb).await;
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
    let first = ledger::create_context(&f.db, incarnation).await.unwrap();
    let second = ledger::create_context(&f.db, incarnation).await.unwrap();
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
    })
}

#[sqlx::test(migrations = false)]
async fn ip_rows_are_platform_infrastructure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.platform_value("edge.rate-limit.pat-lookup-per-minute", &json!(1))
        .await;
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
