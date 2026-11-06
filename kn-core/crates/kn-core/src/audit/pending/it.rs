//! Pending pass tests (spec p2/11 → Audit capacity, Durable transfer).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use kn_audit::Lane;
use kn_audit::pending::PendingPass;
use kn_nats::work::WorkHandler;
use kn_outbox::{Relay, RelaySettings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::Source;
use crate::audit::AuditMetrics;
use crate::audit::it::{Fixture, pat_created};

struct Pass {
    pass: PendingPass<Source>,
    _server: kn_nats::testing::NatsServer,
}

async fn pass(f: &Fixture) -> Pass {
    let (server, nats) = crate::testing::nats().await;
    let relay = Relay::new(
        &f.db,
        f.queue.outbox().clone(),
        Arc::new(nats),
        RelaySettings::default(),
    );
    let source = Source::new(f.db.clone(), f.settings.clone(), f.tenants.clone(), AuditMetrics::new());
    Pass {
        pass: PendingPass::new(f.db.clone(), f.queue.clone(), relay, Arc::new(source)),
        _server: server,
    }
}

async fn make_due(f: &Fixture) {
    f.admin("UPDATE audit_pending SET next_attempt_at = now() - interval '1 second'")
        .await;
    f.admin("UPDATE platform_audit_pending SET next_attempt_at = now() - interval '1 second'")
        .await;
}

/// Each tenant's levels come from its own transaction, so one tenant's closure stays its own.
#[sqlx::test(migrations = false)]
async fn pass_loops_tenants_one_tx_each(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    f.admin("UPDATE audit_pending SET charged_bytes = 1073741824").await;
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert!(!f.queue.capacity().is_open(f.a.uuid(), Lane::Ordinary));
    assert!(f.queue.capacity().is_open(f.b.uuid(), Lane::Ordinary));
}

/// The moved attempt time is written where the enqueue is, so two passes make one attempt.
#[sqlx::test(migrations = false)]
async fn concurrent_passes_enqueue_one_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    make_due(&f).await;
    let before = f.count("SELECT count(*) FROM audit_queue.outbox").await;
    let p = pass(&f).await;
    let (mut one, mut two) = (None, None);
    let (first, second) = tokio::join!(p.pass.once(&mut one), p.pass.once(&mut two));
    first.unwrap();
    second.unwrap();
    // `before` also holds the platform rows of provisioning, each due once.
    let platform = f.count("SELECT count(*) FROM platform_audit_pending").await;
    assert_eq!(
        f.count("SELECT count(*) FROM audit_queue.outbox").await
            + f.count("SELECT count(*) FROM audit_queue.platform_outbox").await,
        before + 1 + 2 * platform
    );
}

#[sqlx::test(migrations = false)]
async fn republishes_nothing_while_a_queue_head_is_old(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    make_due(&f).await;
    f.admin("UPDATE audit_queue.outbox SET created_at = now() - interval '1 day'")
        .await;
    let tenant = f.count("SELECT count(*) FROM audit_queue.outbox").await;
    let platform = f.count("SELECT count(*) FROM audit_queue.platform_outbox").await;
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, tenant);
    assert_eq!(
        f.count("SELECT count(*) FROM audit_queue.platform_outbox").await,
        platform
    );

    // The platform table's head stalls it the same way.
    f.admin("DELETE FROM audit_queue.outbox").await;
    f.admin("UPDATE audit_queue.platform_outbox SET created_at = now() - interval '1 day'")
        .await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, 0);
}

#[sqlx::test(migrations = false)]
async fn failed_probe_skips_republication(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    make_due(&f).await;
    f.admin("ALTER TABLE audit_queue.outbox_partition RENAME TO outbox_partition_gone")
        .await;
    let due = "SELECT count(*) FROM audit_pending WHERE next_attempt_at < now()";
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count(due).await, 1);
}

#[sqlx::test(migrations = false)]
async fn pending_row_is_deleted_only_on_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 1);
    let message = f.messages(&f.a).await.remove(0);
    f.writer.handle(&message).await.unwrap();
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 0);
}

/// A record sends its stored schema version and bytes unchanged, whatever this build's are.
#[sqlx::test(migrations = false)]
async fn republish_after_a_producer_upgrade_keeps_the_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    make_due(&f).await;
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(
        f.count(
            "SELECT count(*) FROM (SELECT DISTINCT payload, headers->>'Kelta-Audit-Schema-Version' FROM audit_queue.outbox) x"
        )
        .await,
        1
    );
    assert_eq!(f.count("SELECT count(*) FROM audit_queue.outbox").await, 2);
}

/// With one pool connection a lookup inside a transaction would never get its own.
#[sqlx::test(migrations = false)]
async fn no_transaction_is_held_across_the_receipt_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with_pool(pool, connect, 1).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let p = pass(&f).await;
    tokio::time::timeout(Duration::from_secs(20), p.pass.once(&mut None))
        .await
        .expect("the pass finished")
        .unwrap();
}

#[sqlx::test(migrations = false)]
async fn platform_records_are_looked_up_and_republished(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let records = f.count("SELECT count(*) FROM platform_audit_pending").await;
    assert_eq!(records, 2);
    make_due(&f).await;
    let queued = f.count("SELECT count(*) FROM audit_queue.platform_outbox").await;
    let p = pass(&f).await;
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(
        f.count("SELECT count(*) FROM audit_queue.platform_outbox").await,
        queued + records
    );
    for message in f.platform_messages().await {
        f.writer.handle(&message).await.unwrap();
    }
    p.pass.once(&mut None).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM platform_audit_pending").await, 0);
}
