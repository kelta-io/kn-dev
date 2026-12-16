//! `core.audit.retention` on the audit fixture (spec p3/04 C10, p10/19 R22a, R29): whole sealed
//! blocks past the class's cutoff go, an anchor stays, unsealed rows are never deleted, receipts
//! stay, usage falls, and an armed run that deleted rows audits itself.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use kn_nats::work::{WorkHandler, WorkMessage};
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::audit::it::{Fixture, T, pat_created};
use crate::audit_chain::retention::{APPLIED, AuditRetention, Bounds};
use crate::audit_chain::seal::Sealer;

fn retention(f: &Fixture) -> Arc<AuditRetention> {
    AuditRetention::new(f.db.clone(), f.settings.clone(), f.queue.clone())
}

fn sealer(f: &Fixture) -> Arc<Sealer> {
    Sealer::new(
        f.db.clone(),
        f.settings.clone(),
        Arc::new(core_protection::FieldKeys::new([7; 32], Vec::new()).unwrap()),
        f.queue.outbox().clone(),
    )
}

fn bounds(dry_run: bool) -> Bounds {
    Bounds {
        default_days: 30,
        class_days: BTreeMap::new(),
        dry_run,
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

/// Moves `ids`' entries 40 days back (the admin connection: the application role may not update
/// an audit row, spec p10/19 R28).
async fn age(f: &Fixture, ids: &[Uuid]) {
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "UPDATE audit_event SET occurred_at = now() - interval '40 days', created_at = now() - interval '40 days' \
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .execute(&mut admin)
    .await
    .unwrap();
}

fn ids(messages: &[WorkMessage]) -> Vec<Uuid> {
    messages.iter().map(|m| m.message_id.unwrap()).collect()
}

async fn usage(f: &Fixture, t: &T) -> (i64, i64) {
    let mut admin = f.tdb.admin().await;
    sqlx::query_as("SELECT stored_bytes, stored_rows FROM audit_storage_usage WHERE tenant_id = $1")
        .bind(t.uuid())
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

async fn anchors(f: &Fixture, t: &T) -> Vec<(String, i64, i64)> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_as("SELECT class, through_block_no, deleted_rows FROM audit_chain_anchor WHERE tenant_id = $1")
        .bind(t.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

async fn applied(f: &Fixture, t: &T) -> Vec<Value> {
    f.messages(t)
        .await
        .iter()
        .filter_map(|m| serde_json::from_slice::<Value>(&m.payload).ok())
        .filter(|envelope| envelope.to_string().contains(&format!("\"{APPLIED}\"")))
        .collect()
}

/// R29: old sealed blocks are deleted whole and lower the usage; another tenant's rows stay; an
/// anchor is left.
#[sqlx::test(migrations = false)]
async fn retention_deletes_whole_blocks_and_writes_an_anchor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 3).await;
    let theirs = stored(&f, &f.b, 1).await;
    age(&f, &ids(&messages)).await;
    age(&f, &ids(&theirs)).await;
    let sealed = sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    assert_eq!((sealed.blocks, sealed.rows), (1, 3));
    let (_, rows) = usage(&f, &f.a).await;
    let out = retention(&f).sweep_with(&f.a.scope, &bounds(false)).await.unwrap();
    assert_eq!(out.output["deleted"], 3);
    assert_eq!(usage(&f, &f.a).await.1, rows - 3);
    assert_eq!(events(&f, &f.a).await, 0);
    assert_eq!(events(&f, &f.b).await, 1, "another tenant's rows stay");
    assert_eq!(anchors(&f, &f.a).await, vec![("default".to_owned(), 1, 3)]);
}

/// R29: an old row that is not sealed yet is never deleted.
#[sqlx::test(migrations = false)]
async fn an_unsealed_old_row_is_sealed_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 2).await;
    age(&f, &ids(&messages)).await;
    let out = retention(&f).sweep_with(&f.a.scope, &bounds(false)).await.unwrap();
    assert_eq!(out.output["deleted"], 0);
    assert_eq!(events(&f, &f.a).await, 2);
    sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    let out = retention(&f).sweep_with(&f.a.scope, &bounds(false)).await.unwrap();
    assert_eq!(out.output["deleted"], 2);
}

/// C10: receipts stay, so a late duplicate of a deleted entry is acknowledged and never stored
/// again.
#[sqlx::test(migrations = false)]
async fn receipts_stay_and_a_late_duplicate_is_acknowledged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 1).await;
    age(&f, &ids(&messages)).await;
    sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    let out = retention(&f).sweep_with(&f.a.scope, &bounds(false)).await.unwrap();
    assert_eq!(out.output["deleted"], 1);
    let usage_after = usage(&f, &f.a).await;
    f.writer.handle(&messages[0]).await.unwrap();
    assert_eq!(events(&f, &f.a).await, 0);
    assert_eq!(usage(&f, &f.a).await, usage_after);
}

/// C10: an armed run that deleted rows writes one `audit.retention-applied` entry naming the
/// class and block range; a dry run deletes nothing and writes none.
#[sqlx::test(migrations = false)]
async fn an_armed_run_is_audited_and_a_dry_run_is_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let messages = stored(&f, &f.a, 2).await;
    age(&f, &ids(&messages)).await;
    sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    let dry = retention(&f).sweep_with(&f.a.scope, &bounds(true)).await.unwrap();
    assert_eq!(
        (dry.output["matched"].as_u64(), dry.output["deleted"].as_u64()),
        (Some(2), Some(0))
    );
    assert_eq!(events(&f, &f.a).await, 2);
    assert!(applied(&f, &f.a).await.is_empty());
    retention(&f).sweep_with(&f.a.scope, &bounds(false)).await.unwrap();
    let entries = applied(&f, &f.a).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    let text = entries[0].to_string();
    assert!(
        text.contains("\"deleted\":2") && text.contains("\"class\":\"default\""),
        "{text}"
    );
}
