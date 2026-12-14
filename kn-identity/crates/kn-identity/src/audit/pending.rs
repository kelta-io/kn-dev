//! kn-identity's pending pass (spec p2/11 → Audit capacity, Durable transfer): `kn_audit`'s
//! [`PendingPass`](kn_audit::pending::PendingPass) with what only this service knows: its tenants,
//! their settings, the open windows' repeats and the receipt lookup through core.

use std::sync::Arc;

use futures::future::BoxFuture;
use kn_audit::pending::PassSource;
use kn_audit::receipts::{Lookup, LookupRequest};
use kn_audit::{AuditError, CapacitySettings};
use kn_db::{TenantScope, TenantTx};
use kn_outbox::{Relay, RelaySettings};
use tokio_util::sync::CancellationToken;

use crate::web::AppState;

const REPEATS: &str = "SELECT COALESCE(sum(observed - 1), 0)::bigint FROM identity.audit_window WHERE tenant_id = $1";

fn source_error(what: &str) -> AuditError {
    AuditError::Source(what.to_owned())
}

/// What the pass reads from the service.
#[derive(Debug)]
pub struct Source {
    state: AppState,
}

impl Source {
    /// The source of `state`.
    pub fn new(state: AppState) -> Self {
        Self { state }
    }
}

impl PassSource for Source {
    fn tenants(&self) -> BoxFuture<'_, kn_audit::Result<Vec<TenantScope>>> {
        Box::pin(async {
            let mut scopes = Vec::new();
            for tenant in self.state.tenants.all() {
                let id = kn_db::TenantId::from_uuid(tenant.id).map_err(|_| source_error("a tenant id"))?;
                scopes.push(crate::store::scope(id));
            }
            Ok(scopes)
        })
    }

    fn settings<'a>(&'a self, tenant: &'a TenantScope) -> BoxFuture<'a, kn_audit::Result<CapacitySettings>> {
        Box::pin(async {
            let values = self
                .state
                .settings
                .tenant(tenant.id())
                .await
                .map_err(|_| source_error("the tenant's settings"))?;
            Ok(super::capacity::settings(&values))
        })
    }

    fn lookup<'a>(
        &'a self,
        _tenant: &'a TenantScope,
        request: LookupRequest,
    ) -> BoxFuture<'a, kn_audit::Result<Lookup>> {
        Box::pin(async move {
            self.state
                .core
                .audit_receipts(request)
                .await
                .map_err(|_| source_error("the receipt lookup"))
        })
    }

    fn extra_ordinary<'a, 'tx>(
        &'a self,
        tx: &'a mut TenantTx<'tx>,
        settings: CapacitySettings,
    ) -> BoxFuture<'a, kn_audit::Result<u64>>
    where
        'tx: 'a,
    {
        Box::pin(async move {
            let tenant = tx.tenant().as_uuid();
            let repeats: i64 = sqlx::query_scalar(REPEATS).bind(tenant).fetch_one(tx.conn()).await?;
            Ok(u64::try_from(repeats)
                .unwrap_or(0)
                .saturating_mul(settings.charge_bytes))
        })
    }
}

/// The pass of `state`'s audit queue, with `relay` for the head-of-queue probe. Runs until `cancel`.
pub async fn run(state: AppState, relay: Relay, cancel: CancellationToken) {
    let pass = kn_audit::pending::PendingPass::new(
        state.db.clone(),
        state.audit.clone(),
        relay,
        Arc::new(Source::new(state.clone())),
    );
    pass.run(cancel).await;
}

/// The audit relay's settings: kn-identity's relay settings. Each relay task holds one pool
/// connection across a publish, so the pool is sized for both relays (`.claude/docs/outbox.md`).
pub fn relay_settings(settings: &crate::settings::IdentitySettings) -> RelaySettings {
    settings.platform().relay()
}

#[cfg(test)]
pub(crate) mod it {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::FutureExt as _;
    use kn_audit::pending::PendingPass;
    use kn_outbox::{AckFuture, OutgoingMessage, PublishAck, PublishFailure, Publisher};
    use serde_json::json;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::audit::it::{events, fast, queued};
    use crate::it::{Check, Stack, stack_with};

    #[derive(Debug, Default)]
    struct Sink;

    impl Publisher for Sink {
        fn send(&self, _msg: OutgoingMessage) -> BoxFuture<'_, Result<AckFuture, PublishFailure>> {
            let ack: AckFuture = futures::future::ready(Ok(PublishAck { duplicate: false })).boxed();
            futures::future::ready(Ok(ack)).boxed()
        }
    }

    fn pending_pass(s: &Stack) -> PendingPass<Source> {
        let state = &s.h.state;
        let relay = Relay::new(
            &state.db,
            state.audit.outbox().clone(),
            Arc::new(Sink),
            RelaySettings::default(),
        );
        PendingPass::new(
            state.db.clone(),
            state.audit.clone(),
            relay,
            Arc::new(Source::new(state.clone())),
        )
    }

    /// One whole pass over every tenant.
    pub(crate) async fn pass(s: &Stack) {
        pending_pass(s).once(&mut None).await.unwrap();
    }

    async fn failed_once(s: &Stack) {
        assert!(matches!(s.check("nobody@example.test", "wrong").await, Check::Failed));
    }

    async fn make_due(s: &Stack) {
        let mut admin = s.tdb.admin().await;
        sqlx::query("UPDATE identity.audit_pending SET next_attempt_at = now() - interval '1 minute'")
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Pending: the pass visits tenants one transaction each, under RLS.
    #[sqlx::test(migrations = false)]
    async fn pass_loops_tenants_one_tx_each(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let during = calls.clone();
        s.h.core.receipts(|r| {
            r.during = Some(Arc::new(move || {
                during.fetch_add(1, Ordering::SeqCst);
            }));
        });
        pass(&s).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one lookup for the one tenant");
    }

    /// Pending: two passes at once enqueue one republication attempt per event.
    #[sqlx::test(migrations = false)]
    async fn concurrent_passes_enqueue_one_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        assert_eq!(queued(&s).await, 1);
        make_due(&s).await;
        let (a, b) = tokio::join!(pass(&s), pass(&s));
        let ((), ()) = (a, b);
        assert_eq!(queued(&s).await, 2, "the first event's row and one republication");
    }

    /// Pending: a queue head older than the interval stops republication.
    #[sqlx::test(migrations = false)]
    async fn republishes_nothing_while_a_queue_head_is_old(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        make_due(&s).await;
        let mut admin = s.tdb.admin().await;
        sqlx::query("UPDATE identity_audit_queue.outbox SET created_at = now() - interval '1 day'")
            .execute(&mut admin)
            .await
            .unwrap();
        pass(&s).await;
        assert_eq!(queued(&s).await, 1);
    }

    /// Pending: a probe that fails skips republication for the pass.
    #[sqlx::test(migrations = false)]
    async fn failed_probe_skips_republication(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        make_due(&s).await;
        let mut admin = s.tdb.admin().await;
        sqlx::query("ALTER TABLE identity_audit_queue.outbox RENAME COLUMN created_at TO created")
            .execute(&mut admin)
            .await
            .unwrap();
        pass(&s).await;
        sqlx::query("ALTER TABLE identity_audit_queue.outbox RENAME COLUMN created TO created_at")
            .execute(&mut admin)
            .await
            .unwrap();
        assert_eq!(queued(&s).await, 1);
    }

    /// Pending: the row goes only on STORED.
    #[sqlx::test(migrations = false)]
    async fn pending_row_is_deleted_only_on_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        pass(&s).await;
        assert_eq!(events(&s).await.len(), 1, "missing keeps the record");
        s.h.core.receipts(|r| r.failing = true);
        pending_pass(&s).once(&mut None).await.unwrap();
        assert_eq!(events(&s).await.len(), 1, "a failed lookup keeps the record");
        s.h.core.receipts(|r| {
            r.failing = false;
            r.store_all = true;
        });
        pass(&s).await;
        assert!(events(&s).await.is_empty());
    }

    /// Pending: republication sends the record's own bytes, so the digest survives an upgrade.
    #[sqlx::test(migrations = false)]
    async fn republish_after_a_producer_upgrade_keeps_the_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = stack_with(pool, connect, fast(), false).await;
        failed_once(&s).await;
        make_due(&s).await;
        let mut admin = s.tdb.admin().await;
        let digest = || "SELECT digest FROM identity.audit_pending";
        let before: Vec<u8> = sqlx::query_scalar(digest()).fetch_one(&mut admin).await.unwrap();
        pass(&s).await;
        let payloads: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM identity_audit_queue.outbox")
            .fetch_all(&mut admin)
            .await
            .unwrap();
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0], payloads[1]);
        let after: Vec<u8> = sqlx::query_scalar(digest()).fetch_one(&mut admin).await.unwrap();
        assert_eq!(before, after);
    }

    /// Pending: the lookup runs with no transaction open, on a pool of one.
    #[sqlx::test(migrations = false)]
    async fn no_transaction_is_held_across_the_receipt_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
        let s = crate::it::stack_with_pool_max(pool, connect, fast(), false, Some(1)).await;
        failed_once(&s).await;
        let scope = crate::store::scope(s.tenant_id());
        s.h.core.receipts(|r| r.probe = Some((s.h.state.db.clone(), scope)));
        pass(&s).await;
        let mut probed = false;
        s.h.core.receipts(|r| probed = r.probed);
        assert!(probed, "the pool's one connection was free during the lookup");
    }

    /// Open windows' repeats count against `ordinary` in the pass.
    #[sqlx::test(migrations = false)]
    async fn level_adds_open_windows_repeats(pool: PgPoolOptions, connect: PgConnectOptions) {
        let values = [fast(), vec![(crate::audit::capacity::ORDINARY_BYTES, json!(100_000))]].concat();
        let s = stack_with(pool, connect, values, false).await;
        failed_once(&s).await;
        failed_once(&s).await;
        let scope = crate::store::scope(s.tenant_id());
        let source = Source::new(s.h.state.clone());
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let settings = kn_audit::CapacitySettings::default();
        let extra = source.extra_ordinary(&mut tx, settings).await.unwrap();
        assert_eq!(extra, settings.charge_bytes);
        tx.commit().await.unwrap();
    }
}
