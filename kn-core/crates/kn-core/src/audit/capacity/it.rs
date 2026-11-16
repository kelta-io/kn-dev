//! Capacity integration tests (spec p2/11 → Audit capacity).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use kn_audit::Lane;
use kn_audit::pending::PendingPass;
use kn_outbox::{Relay, RelaySettings};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::audit::AuditMetrics;
use crate::audit::it::{Fixture, pat_created};
use crate::audit::pending::Source;

/// The pass reads each lane under RLS: a tenant's level holds only its own records, and it comes
/// from that tenant's transaction, on a pool of one.
#[sqlx::test(migrations = false)]
async fn pass_runs_in_one_tenant_tx_each(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::with_pool(pool, connect, 1).await;
    f.enqueue(&f.b, pat_created(f.b.admin)).await;
    f.admin("UPDATE audit_pending SET charged_bytes = 1073741824").await;
    let (_server, nats) = crate::testing::nats().await;
    let relay = Relay::new(
        &f.db,
        f.queue.outbox().clone(),
        Arc::new(nats),
        RelaySettings::default(),
    );
    let source = Source::new(f.db.clone(), f.settings.clone(), f.tenants.clone(), AuditMetrics::new());
    let pass = PendingPass::new(f.db.clone(), f.queue.clone(), relay, Arc::new(source));
    pass.once(&mut None).await.unwrap();
    assert!(f.queue.capacity().is_open(f.a.uuid(), Lane::Ordinary));
    assert!(!f.queue.capacity().is_open(f.b.uuid(), Lane::Ordinary));
}
