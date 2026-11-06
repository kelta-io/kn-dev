//! Core's pending pass (spec p2/11 → Audit capacity, Durable transfer): `kn_audit`'s
//! [`PendingPass`] with what only core knows: its tenants, their settings, and its own tables for
//! the receipt lookup. It also holds `platform_audit_pending`.

use std::sync::Arc;

use futures::future::BoxFuture;
use kn_audit::pending::{PassSource, PendingPass};
use kn_audit::receipts::{Lookup, LookupItem, LookupRequest};
use kn_audit::{AuditError, AuditQueue, CapacitySettings};
use kn_db::{Db, TenantScope, TenantTx};
use kn_outbox::Relay;
use kn_settings::Settings;
use tokio_util::sync::CancellationToken;

use core_tenancy::TenantRegistry;

use super::{AuditMetrics, capacity, receipts};

fn source_error(what: impl std::fmt::Display) -> AuditError {
    AuditError::Source(what.to_string())
}

/// What the pass reads from core.
#[derive(Clone)]
pub struct Source {
    db: Db,
    settings: Settings,
    tenants: TenantRegistry,
    metrics: AuditMetrics,
}

impl Source {
    /// A source over `db`.
    pub fn new(db: Db, settings: Settings, tenants: TenantRegistry, metrics: AuditMetrics) -> Self {
        Self {
            db,
            settings,
            tenants,
            metrics,
        }
    }
}

impl PassSource for Source {
    fn tenants(&self) -> BoxFuture<'_, kn_audit::Result<Vec<TenantScope>>> {
        Box::pin(async { Ok(self.tenants.snapshot().iter().map(|tenant| tenant.scope()).collect()) })
    }

    fn settings<'a>(&'a self, tenant: &'a TenantScope) -> BoxFuture<'a, kn_audit::Result<CapacitySettings>> {
        Box::pin(async {
            let view = self.settings.tenant(tenant.id()).await.map_err(source_error)?;
            Ok(capacity::settings(&view))
        })
    }

    fn lookup<'a>(
        &'a self,
        tenant: &'a TenantScope,
        request: LookupRequest,
    ) -> BoxFuture<'a, kn_audit::Result<Lookup>> {
        Box::pin(async move {
            let asked = receipts::parsed(&request.items).ok_or_else(|| source_error("a digest"))?;
            let (states, storage, stored) = receipts::read(&self.db, &self.settings, tenant, &asked, None)
                .await
                .map_err(source_error)?;
            self.metrics.storage(tenant.id().as_uuid(), stored);
            Ok(Lookup { states, storage })
        })
    }

    fn extra_ordinary<'a, 'tx>(
        &'a self,
        _tx: &'a mut TenantTx<'tx>,
        _settings: CapacitySettings,
    ) -> BoxFuture<'a, kn_audit::Result<u64>>
    where
        'tx: 'a,
    {
        // Core has no coalescing windows.
        Box::pin(async { Ok(0) })
    }

    fn has_platform_records(&self) -> bool {
        true
    }

    fn platform_lookup(&self, items: Vec<LookupItem>) -> BoxFuture<'_, kn_audit::Result<Lookup>> {
        Box::pin(async move {
            let asked = receipts::parsed(&items).ok_or_else(|| source_error("a digest"))?;
            let states = receipts::read_platform(&self.db, &asked).await.map_err(source_error)?;
            Ok(Lookup {
                states,
                ..Lookup::default()
            })
        })
    }
}

/// The pass over `queue`, with `relay` for the head-of-queue probe. Runs until `cancel`.
pub async fn run(db: Db, queue: AuditQueue, relay: Relay, source: Source, cancel: CancellationToken) {
    PendingPass::new(db, queue, relay, Arc::new(source)).run(cancel).await;
}

#[cfg(test)]
mod it;
