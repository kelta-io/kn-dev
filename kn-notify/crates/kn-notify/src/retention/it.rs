#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::store::tests::{Stack, setup};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
/// One log row of `scope` in `status`, created `days` ago.
pub(crate) async fn row(stack: &Stack, scope: &TenantScope, status: &str, days: i32) -> Uuid {
    let id = Uuid::now_v7();
    let (body, lease, sent) = match status {
        "QUEUED" => ("'\\x00'::bytea", "NULL", "NULL"),
        "SENDING" => ("'\\x00'::bytea", "now() + interval '1 minute'", "NULL"),
        "SENT" => ("NULL", "NULL", "now()"),
        _ => ("NULL", "NULL", "NULL"),
    };
    let sql: &'static str = Box::leak(
        format!(
            "INSERT INTO notify.email_message (id, tenant_id, recipient, template_key, locale, template_version, \
             subject, body_html, status, lease_until, source, created_at, sent_at) \
             VALUES ($1, $2, 'ada@example.com', 'user.invite', 'en', 1, 'Welcome', {body}, '{status}', {lease}, \
             'api', now() - make_interval(days => $3), {sent})"
        )
        .into_boxed_str(),
    );
    let mut admin = stack.tdb.admin().await;
    sqlx::query(sql)
        .bind(id)
        .bind(scope.id().as_uuid())
        .bind(days)
        .execute(&mut admin)
        .await
        .unwrap();
    id
}
/// The `(status, age in days)` of `scope`'s rows, oldest first.
pub(crate) async fn rows(stack: &Stack, scope: &TenantScope) -> Vec<(String, i32)> {
    let mut admin = stack.tdb.admin().await;
    sqlx::query_as(
        "SELECT status, round(extract(epoch FROM now() - created_at) / 86400)::integer \
         FROM notify.email_message WHERE tenant_id = $1 ORDER BY created_at, id",
    )
    .bind(scope.id().as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}
fn armed(batch_size: u64, max_batches: u64) -> Bounds {
    Bounds {
        max_age_days: 90,
        dry_run: false,
        batch_size,
        max_batches,
    }
}
/// C14: ended rows older than the window go, oldest first in bounded batches; queued and sending
/// rows stay at any age, and the other tenant's rows are untouched. A dry run deletes nothing.
#[sqlx::test(migrations = false)]
async fn sent_and_failed_go_queued_and_sending_stay(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    for (status, days) in [
        ("SENT", 400),
        ("FAILED", 300),
        ("SENT", 200),
        ("QUEUED", 500),
        ("SENDING", 500),
        ("SENT", 10),
        ("FAILED", 1),
    ] {
        row(&stack, &stack.a, status, days).await;
    }
    row(&stack, &stack.b, "SENT", 400).await;
    let dry = sweep(
        &stack.db,
        &stack.a,
        Bounds {
            dry_run: true,
            ..armed(2, 20)
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert_eq!((dry.matched, dry.deleted, dry.remaining), (3, 0, false));
    assert_eq!(dry.output()["dryRun"], true);
    assert_eq!(rows(&stack, &stack.a).await.len(), 7);
    let first = sweep(&stack.db, &stack.a, armed(2, 1), jiff::Timestamp::now())
        .await
        .unwrap();
    assert_eq!((first.deleted, first.remaining), (2, true));
    let rest = sweep(&stack.db, &stack.a, armed(2, 20), jiff::Timestamp::now())
        .await
        .unwrap();
    assert_eq!((rest.deleted, rest.remaining), (1, false));
    let left = rows(&stack, &stack.a).await;
    assert_eq!(
        left,
        [
            ("QUEUED".to_owned(), 500),
            ("SENDING".to_owned(), 500),
            ("SENT".to_owned(), 10),
            ("FAILED".to_owned(), 1)
        ]
    );
    assert_eq!(rows(&stack, &stack.b).await, [("SENT".to_owned(), 400)]);
    let output = rest.output();
    let mut keys: Vec<&str> = output
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["cutoff", "deleted", "dryRun", "matched", "remaining"]
    );
    stack.db.close().await;
}
/// C4: the selects go through `email_message_ended`, and no statement counts the table.
#[sqlx::test(migrations = false)]
async fn the_selects_use_the_ended_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    for select in [SELECT, SELECT_LOCKED] {
        let explain: &'static str = Box::leak(format!("EXPLAIN {select}").into_boxed_str());
        let mut tx = stack
            .db
            .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        sqlx::query("SET LOCAL enable_seqscan = off")
            .execute(tx.conn())
            .await
            .unwrap();
        let plan = sqlx::query_scalar::<_, String>(explain)
            .bind(stack.a.id().as_uuid())
            .bind(jiff::Timestamp::now().as_microsecond())
            .bind(0_i64)
            .bind(Uuid::nil())
            .bind(1000_i64)
            .fetch_all(tx.conn())
            .await
            .unwrap()
            .join("\n");
        tx.rollback().await.unwrap();
        assert!(plan.contains("email_message_ended"), "{plan}");
    }
    for statement in [SELECT, SELECT_LOCKED, DELETE] {
        assert!(!statement.to_lowercase().contains("count("), "{statement}");
    }
    stack.db.close().await;
}
/// The cutoff is the run's `dueAt` less the window, never the time an attempt arrives: a run
/// retried later selects against the same instant (Phase 5 gate diagnostic 2, `job.idempotent`).
#[test]
fn the_cutoff_is_the_due_time_less_the_window() {
    let due: jiff::Timestamp = "2026-11-08T03:07:00Z".parse().unwrap();
    assert_eq!(cutoff(due, 90).to_string(), "2026-08-10T03:07:00Z");
    assert_eq!(cutoff(due, 1).to_string(), "2026-11-07T03:07:00Z");
    assert_eq!(cutoff(due, u64::MAX), jiff::Timestamp::MIN);
}
