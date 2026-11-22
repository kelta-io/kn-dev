//! The sweep against the integration stack (kn-dev spec p6/04 C12, → Lifecycle).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::{Budget, MAX_COMPARED, MAX_PARENTS, MAX_ROWS, Output, run};
use crate::it::{Access, PDF, Stack};
use crate::ops::FilesError;
use crate::settings::{CHECK_TIMEOUT, MAX_TENANT_BYTES};
use kn_config::Secret;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use uuid::Uuid;

fn assertion() -> Secret<String> {
    Secret::new("job-assertion".to_owned())
}

async fn sweep(s: &Stack) -> Output {
    let answer = s.sweep().await;
    assert_eq!(answer.status, http::StatusCode::OK, "{:?}", answer.json());
    let body = answer.json().unwrap();
    let out = body.get("output").cloned().unwrap_or(body);
    Output {
        parents_checked: out["parentsChecked"].as_u64().unwrap(),
        parents_gone: out["parentsGone"].as_u64().unwrap(),
        expired: out["expired"].as_u64().unwrap(),
        deleted: out["deleted"].as_u64().unwrap(),
        changed: out["changed"].as_u64().unwrap(),
        complete: out["complete"].as_bool().unwrap(),
    }
}

/// Moves `id`'s creation an hour back: its upload link (and the expiry margin) has passed.
async fn age(s: &Stack, id: Uuid) {
    s.admin(&format!(
        "UPDATE files.attachment SET created_at = now() - interval '1 hour' WHERE id = '{id}'"
    ))
    .await;
}

/// C12 step 3: a row left `DELETING` by a crash between the row change and the object delete (or
/// by a store that failed then) is finished by a later run: the object, then the row.
#[sqlx::test(migrations = false)]
async fn deleting_rows_finish_after_a_crash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let row = s.stored("cases", "r1", PDF).await;
    age(&s, row.id).await;
    s.admin(&format!(
        "UPDATE files.attachment SET status = 'DELETING', deleting_at = now(), delete_reason = 'caller' WHERE id = '{}'",
        row.id
    ))
    .await;
    s.store.down.store(true, Ordering::Relaxed);
    let out = sweep(&s).await;
    assert_eq!(out.deleted, 0);
    assert_eq!(s.status(row.id).await.as_deref(), Some("DELETING"));
    s.store.down.store(false, Ordering::Relaxed);
    let out = sweep(&s).await;
    assert_eq!(out.deleted, 1);
    assert_eq!(s.status(row.id).await, None);
    assert!(!s.store.has(&s.key(row.id)));
}

/// C12 step 2: a `PENDING` row older than the upload TTL + 15 minutes is expired and, its link
/// having passed, finished in the same run; a fresh one stays.
#[sqlx::test(migrations = false)]
async fn expired_pending_go(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let old = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(old.id), PDF);
    age(&s, old.id).await;
    let fresh = s.create("cases", "r1", PDF).await;
    let out = sweep(&s).await;
    assert_eq!((out.expired, out.deleted), (1, 1));
    assert_eq!(s.status(old.id).await, None);
    assert!(!s.store.has(&s.key(old.id)));
    assert_eq!(s.status(fresh.id).await.as_deref(), Some("PENDING"));
    let events = s.audit_payloads().await;
    assert!(serde_json::to_string(&events).unwrap().contains("expired"));
}

/// C12 step 1: a parent record or collection that is gone marks its rows `DELETING`
/// (`parent-gone`); a parent that exists is stamped; an `exists` check that fails takes nothing
/// for gone.
#[sqlx::test(migrations = false)]
async fn gone_parents_go(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let kept = s.stored("cases", "r1", PDF).await;
    let gone = s.stored("cases", "r2", PDF).await;
    let dropped = s.stored("old", "r3", PDF).await;
    s.core.set(
        "cases",
        "r2",
        Access {
            exists: false,
            ..Access::default()
        },
    );
    s.core
        .gone_collections
        .lock()
        .unwrap()
        .push("old".to_owned());
    s.core.fail.store(503, Ordering::Relaxed);
    let out = sweep(&s).await;
    assert_eq!(out.parents_gone, 0);
    assert!(!out.complete);
    for id in [kept.id, gone.id, dropped.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("STORED"));
    }
    s.core.fail.store(0, Ordering::Relaxed);
    s.core.asked.lock().unwrap().clear();
    let out = sweep(&s).await;
    assert_eq!((out.parents_checked, out.parents_gone), (3, 2));
    assert_eq!(s.status(kept.id).await.as_deref(), Some("STORED"));
    for id in [gone.id, dropped.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("DELETING"));
    }
    let mut admin = s.tdb.admin().await;
    let reasons: Vec<String> =
        sqlx::query_scalar("SELECT delete_reason FROM files.attachment WHERE status = 'DELETING'")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(reasons, ["parent-gone", "parent-gone"]);
    let checked: bool =
        sqlx::query_scalar("SELECT checked_at IS NOT NULL FROM files.attachment WHERE id = $1")
            .bind(kept.id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(checked);
    let asked = s.core.asked.lock().unwrap().clone();
    assert!(asked.iter().all(|a| a.action == "exists"));
    assert!(asked.iter().any(|a| a.collection == "old"));
}

/// C12: each step takes at most its bound in one run (500 parents, 500 expired, 500 finished,
/// 100 compared); the rest waits for the next run.
#[sqlx::test(migrations = false)]
async fn each_step_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let tenant = s.tenant.as_uuid();
    let user = s.user;
    let digest = crate::it::sha256_hex(PDF);
    s.admin(&format!(
        "INSERT INTO files.attachment (id, tenant_id, collection, record, name, size, declared_type, sha256, status, \
         created_by_type, created_by_id, created_at) \
         SELECT gen_random_uuid(), '{tenant}', 'cases', 'p' || n, 'a.pdf', 10, 'application/pdf', '{digest}', 'PENDING', \
         'user', '{user}', now() - interval '1 hour' FROM generate_series(1, {}) AS n",
        MAX_ROWS + 10
    ))
    .await;
    s.admin(&format!(
        "INSERT INTO files.attachment (id, tenant_id, collection, record, name, size, declared_type, sha256, status, \
         content_type, stored_at, etag, created_by_type, created_by_id) \
         SELECT gen_random_uuid(), '{tenant}', 'cases', 's' || n, 'a.pdf', 10, 'application/pdf', '{digest}', 'STORED', \
         'application/pdf', now(), '\"e\"', 'user', '{user}' FROM generate_series(1, {}) AS n",
        MAX_PARENTS + 10
    ))
    .await;
    let out = sweep(&s).await;
    assert_eq!(out.parents_checked, u64::from(MAX_PARENTS));
    assert_eq!(out.expired, u64::from(MAX_ROWS));
    assert_eq!(out.deleted, u64::from(MAX_ROWS));
    // No object is stored for these rows: each one compared is changed.
    assert_eq!(out.changed, u64::from(MAX_COMPARED));
    let mut admin = s.tdb.admin().await;
    let pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM files.attachment WHERE status = 'PENDING'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(pending, 10);
}

/// S3: the run stops between items when its budget, or 5 s before the assertion's `exp`, is
/// near, even while core's check stalls; what it did not reach waits for the next run.
#[sqlx::test(migrations = false)]
async fn stops_before_the_assertion_expires(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::with(pool, connect, &[(CHECK_TIMEOUT, Value::from(10_000))]).await;
    let row = s.stored("cases", "r1", PDF).await;
    let expiring = Budget::new(Some(jiff::Timestamp::now().as_second() + 4));
    let out = run(&s.files, s.tenant, &assertion(), expiring)
        .await
        .unwrap();
    assert!(!out.complete);
    assert_eq!(out, Output::default());
    s.core.hang.store(true, Ordering::Relaxed);
    let started = Instant::now();
    let out = run(
        &s.files,
        s.tenant,
        &assertion(),
        Budget::ending_in(Duration::from_millis(300)),
    )
    .await
    .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(!out.complete);
    assert_eq!(out.parents_gone, 0);
    assert_eq!(s.status(row.id).await.as_deref(), Some("STORED"));
}

/// C12 step 4: an object whose `ETag` is not the one completed, or that is gone, is marked
/// (`mismatch`); an unchanged one is stamped and stays.
#[sqlx::test(migrations = false)]
async fn a_changed_object_is_marked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let same = s.stored("cases", "r1", PDF).await;
    let changed = s.stored("cases", "r1", PDF).await;
    let missing = s.stored("cases", "r1", PDF).await;
    s.store.put(&s.key(changed.id), PDF);
    s.store.remove(&s.key(missing.id));
    let out = sweep(&s).await;
    assert_eq!(out.changed, 2);
    assert_eq!(s.status(same.id).await.as_deref(), Some("STORED"));
    for id in [changed.id, missing.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("DELETING"));
    }
}

/// → Lifecycle: a deleted `PENDING` row stays `DELETING` until its upload link expires, so bytes
/// a late `PUT` writes are still a row's, and it counts toward the tenant's budget until then.
#[sqlx::test(migrations = false)]
async fn a_deleted_pending_row_outlives_its_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let budget = PDF.len() as u64 + 1;
    let s = Stack::with(pool, connect, &[(MAX_TENANT_BYTES, Value::from(budget))]).await;
    let row = s.create("cases", "r1", PDF).await;
    s.files.delete(&s.caller(), row.id).await.unwrap();
    assert_eq!(s.status(row.id).await.as_deref(), Some("DELETING"));
    let out = sweep(&s).await;
    assert_eq!(out.deleted, 0);
    assert_eq!(s.status(row.id).await.as_deref(), Some("DELETING"));
    let refused = s
        .files
        .create(&s.caller(), crate::it::create_input("cases", "r1", PDF))
        .await;
    assert!(
        matches!(refused, Err(FilesError::StorageFull { .. })),
        "{:?}",
        refused.err()
    );
    // A late upload lands while the row is still there.
    s.store.put(&s.key(row.id), PDF);
    age(&s, row.id).await;
    let out = sweep(&s).await;
    assert_eq!(out.deleted, 1);
    assert_eq!(s.status(row.id).await, None);
    assert!(!s.store.has(&s.key(row.id)));
    s.files
        .create(&s.caller(), crate::it::create_input("cases", "r1", PDF))
        .await
        .unwrap();
}
