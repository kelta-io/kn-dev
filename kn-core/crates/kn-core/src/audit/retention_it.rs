//! `core.audit.retention` on the audit fixture (spec p3/04 C10, test map
//! `core_audit::retention::…`): the sweep deletes old entries and lowers the tenant's usage,
//! receipts stay, and an armed run that deleted rows audits itself.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use core_jobs::retention::audit::{APPLIED, Audit};
use core_jobs::retention::{Bounds, Extra, Retention};
use kn_nats::work::{WorkHandler, WorkMessage};
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::audit::it::{Fixture, T, pat_created};

fn sweep(f: &Fixture) -> Retention<Audit> {
    Retention::new(f.db.clone(), f.settings.clone(), Audit::new(f.queue.clone()))
}

fn bounds(dry_run: bool) -> Bounds {
    Bounds {
        max_age_days: 30,
        dry_run,
        batch_size: 2,
        max_batches: 20,
    }
}

/// `n` entries of the tenant, stored by the writer: their messages.
async fn stored(f: &Fixture, t: &T, n: usize) -> Vec<WorkMessage> {
    for _ in 0..n {
        f.enqueue(t, pat_created(t.admin)).await;
    }
    let messages = f.messages(t).await;
    for message in &messages {
        f.writer.handle(message).await.unwrap();
    }
    messages
}

/// Moves `ids`' entries 40 days back.
async fn age(f: &Fixture, ids: &[Uuid]) {
    let mut admin = f.tdb.admin().await;
    sqlx::query("UPDATE audit_event SET occurred_at = now() - interval '40 days' WHERE id = ANY($1)")
        .bind(ids)
        .execute(&mut admin)
        .await
        .unwrap();
}

fn ids(messages: &[WorkMessage]) -> Vec<Uuid> {
    messages.iter().map(|m| m.message_id.unwrap()).collect()
}

/// `(stored_bytes, stored_rows)` of the tenant.
async fn usage(f: &Fixture, t: &T) -> (i64, i64) {
    let mut admin = f.tdb.admin().await;
    sqlx::query_as("SELECT stored_bytes, stored_rows FROM audit_storage_usage WHERE tenant_id = $1")
        .bind(t.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn payload_bytes(f: &Fixture, ids: &[Uuid]) -> i64 {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT COALESCE(sum(payload_bytes), 0)::bigint FROM audit_event WHERE id = ANY($1)")
        .bind(ids)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn events(f: &Fixture, t: &T) -> i64 {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM audit_event WHERE tenant_id = $1")
        .bind(t.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The tenant's pending `audit.retention-applied` entries, as their envelopes.
async fn applied(f: &Fixture, t: &T) -> Vec<Value> {
    f.messages(t)
        .await
        .iter()
        .map(|m| serde_json::from_slice::<Value>(&m.payload).unwrap())
        .filter(|envelope| envelope.to_string().contains(&format!("\"{APPLIED}\"")))
        .collect()
}

/// C10: an armed run deletes the entries older than the window, in batches that lower the
/// tenant's usage by the rows and bytes they removed; the other tenant's entries stay.
#[sqlx::test(migrations = false)]
async fn deletes_old_entries_and_lowers_storage_usage(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 3).await;
    let theirs = stored(&f, &f.b, 1).await;
    let old = ids(&messages[..2]);
    age(&f, &old).await;
    age(&f, &ids(&theirs)).await;
    let (bytes, rows) = usage(&f, &f.a).await;
    let removed = payload_bytes(&f, &old).await;
    assert!(removed > 0);
    let out = sweep(&f).sweep(&f.a.scope, bounds(false), &Extra::None).await.unwrap();
    assert_eq!((out.matched, out.deleted), (2, 2));
    assert_eq!(usage(&f, &f.a).await, (bytes - removed, rows - 2));
    assert_eq!(events(&f, &f.a).await, 1);
    assert_eq!(events(&f, &f.b).await, 1);
}

/// C10: receipts stay, so a late duplicate of a deleted entry is acknowledged and never stored
/// again.
#[sqlx::test(migrations = false)]
async fn receipts_stay_and_a_late_duplicate_is_acknowledged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 1).await;
    age(&f, &ids(&messages)).await;
    let out = sweep(&f).sweep(&f.a.scope, bounds(false), &Extra::None).await.unwrap();
    assert_eq!(out.deleted, 1);
    let usage_after = usage(&f, &f.a).await;
    f.writer.handle(&messages[0]).await.unwrap();
    assert_eq!(events(&f, &f.a).await, 0);
    assert_eq!(usage(&f, &f.a).await, usage_after);
    let mut admin = f.tdb.admin().await;
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_receipt WHERE event_id = $1")
        .bind(messages[0].message_id.unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(receipts, 1);
}

/// C10: an armed run that deleted rows writes one `audit.retention-applied` entry with its cutoff
/// and count; one that deleted nothing writes none.
#[sqlx::test(migrations = false)]
async fn an_armed_run_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let sweep = sweep(&f);
    sweep.sweep(&f.a.scope, bounds(false), &Extra::None).await.unwrap();
    assert!(applied(&f, &f.a).await.is_empty());
    let messages = stored(&f, &f.a, 2).await;
    age(&f, &ids(&messages)).await;
    let out = sweep.sweep(&f.a.scope, bounds(false), &Extra::None).await.unwrap();
    let entries = applied(&f, &f.a).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    let text = entries[0].to_string();
    assert!(text.contains("\"deleted\":2"), "{text}");
    assert!(text.contains(&format!("\"cutoff\":\"{}\"", out.cutoff)), "{text}");
    // The entry itself is stored like any other.
    let message = f
        .messages(&f.a)
        .await
        .into_iter()
        .find(|m| String::from_utf8_lossy(&m.payload).contains(APPLIED))
        .unwrap();
    f.writer.handle(&message).await.unwrap();
}

/// C10: a dry run deletes nothing and writes no entry.
#[sqlx::test(migrations = false)]
async fn dry_run_writes_no_audit_entry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 2).await;
    age(&f, &ids(&messages)).await;
    let usage_before = usage(&f, &f.a).await;
    let out = sweep(&f).sweep(&f.a.scope, bounds(true), &Extra::None).await.unwrap();
    assert_eq!((out.matched, out.deleted), (2, 0));
    assert_eq!(events(&f, &f.a).await, 2);
    assert_eq!(usage(&f, &f.a).await, usage_before);
    assert!(applied(&f, &f.a).await.is_empty());
}
