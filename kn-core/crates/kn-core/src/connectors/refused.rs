//! The coalesced `connector-inbound.refused` audit event (kn-dev spec p10/16 R40, p5/08's
//! coalescing): the first refused delivery of a connector opens a window and writes the first
//! event; the refusals after it only count, in `connector_inbound_audit`; a job at the window's end
//! writes the closed event with the count and drops the row. A flood so writes two events per
//! connector per window, never one per request.
//!
//! The receiver calls [`record`] **after** its answer is decided and only for a connector that
//! exists and takes deliveries, so the answer's bytes and its path never vary with it (R21) and a
//! stranger's invented names write nothing.

use core_connectors::call::StoreError;
use core_outbox::Emitter;
use jiff::{SignedDuration, Timestamp};
use kn_audit::details::{Coalescing, ConnectorInboundRefused};
use kn_audit::{Actor, AuditEvent, Target};
use kn_db::{Db, NodeBinding, TenantScope};
use kn_jobs::{JobQueue, NewJob};
use serde_json::json;
use uuid::Uuid;

use super::ATTEMPT_KIND;
use super::runtime::Connectors;

/// The setting of the window's length.
pub const WINDOW: &str = "connectors.inbound.audit-window-seconds";
/// The `task` of the closing job.
pub const CLOSE_TASK: &str = "refused-close";

fn failed(error: impl std::fmt::Display) -> StoreError {
    tracing::warn!(error = %error, "a refused connector delivery could not be audited");
    StoreError("the audit write failed".into())
}

/// Counts one refused delivery of `connector`; the first of a window writes the first event and
/// schedules the close.
///
/// # Errors
/// The statements', or the audit queue's.
pub async fn record(runtime: &Connectors, tenant: &TenantScope, connector: &str) -> Result<(), StoreError> {
    let window = runtime.settings_view(tenant).await.u64_or(WINDOW, 300);
    record_in(
        runtime.db(),
        runtime.emitter(),
        runtime.queue(),
        tenant,
        connector,
        window,
    )
    .await
}

/// [`record`] over its parts, `window` in seconds (clamped to a day).
///
/// # Errors
/// The statements', or the audit queue's.
pub async fn record_in(
    db: &Db,
    emitter: &Emitter,
    queue: &JobQueue,
    tenant: &TenantScope,
    connector: &str,
    window: u64,
) -> Result<(), StoreError> {
    let window = window.clamp(1, 86_400);
    let mut tx = db
        .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/refused-audit"))
        .await
        .map_err(failed)?;
    let (opened, window_id, first_event, started): (bool, Uuid, Uuid, String) = sqlx::query_as(
        "INSERT INTO connector_inbound_audit (tenant_id, connector, window_started_at) VALUES ($1, $2, now()) \
         ON CONFLICT (tenant_id, connector) DO UPDATE SET repeats = connector_inbound_audit.repeats + 1 \
         RETURNING (xmax = 0), window_id, first_event_id, \
                   replace((window_started_at AT TIME ZONE 'UTC')::text, ' ', 'T') || 'Z'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(connector)
    .fetch_one(tx.conn())
    .await
    .map_err(failed)?;
    let mut pending = Vec::new();
    if opened {
        let started_at: Timestamp = started.parse().map_err(failed)?;
        let ends = started_at.checked_add(SignedDuration::from_secs(i64::try_from(window).unwrap_or(300)));
        let ends = ends.map_err(failed)?;
        let details = ConnectorInboundRefused {
            connector: connector.to_owned(),
            coalescing: Some(Coalescing::first(window_id, ends.to_string(), false)),
            repeats: None,
        };
        let event = AuditEvent::builder("connector-inbound.refused")
            .id(first_event)
            .actor(Actor::system())
            .target(Some(Target::new(
                "connector",
                connector.to_owned(),
                Some(connector.to_owned()),
            )))
            .details(&details)
            .build()
            .map_err(failed)?;
        let audit = emitter.audit().ok_or_else(|| failed("no audit queue"))?;
        pending.push(kn_audit::enqueue(audit, &mut tx, event).await.map_err(failed)?);
        let context = kn_jobs::NodeContext::system(tx.tenant(), "core.connectors.attempt");
        queue
            .enqueue(
                &mut tx,
                &context,
                NewJob::new(ATTEMPT_KIND, json!({"task": CLOSE_TASK, "connector": connector}))
                    .after(std::time::Duration::from_secs(window)),
            )
            .await
            .map_err(failed)?;
    }
    emitter.outbox().commit(tx, pending).await.map_err(failed)?;
    Ok(())
}

/// Closes `connector`'s window: the closed event with the count, and the row goes.
///
/// # Errors
/// The statements', or the audit queue's.
pub async fn close(runtime: &Connectors, tenant: &TenantScope, connector: &str) -> Result<(), StoreError> {
    close_in(runtime.db(), runtime.emitter(), tenant, connector).await
}

/// [`close`] over its parts.
///
/// # Errors
/// The statements', or the audit queue's.
pub async fn close_in(db: &Db, emitter: &Emitter, tenant: &TenantScope, connector: &str) -> Result<(), StoreError> {
    let mut tx = db
        .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/refused-audit"))
        .await
        .map_err(failed)?;
    let row: Option<(Uuid, Uuid, String, i32)> = sqlx::query_as(
        "DELETE FROM connector_inbound_audit WHERE tenant_id = $1 AND connector = $2 \
         RETURNING window_id, first_event_id, \
                   replace((window_started_at AT TIME ZONE 'UTC')::text, ' ', 'T') || 'Z', repeats",
    )
    .bind(tx.tenant().as_uuid())
    .bind(connector)
    .fetch_optional(tx.conn())
    .await
    .map_err(failed)?;
    let Some((window_id, first_event, started, repeats)) = row else {
        return Ok(());
    };
    let details = ConnectorInboundRefused {
        connector: connector.to_owned(),
        coalescing: Some(Coalescing::closed(window_id, started.clone(), first_event, false)),
        repeats: Some(u64::try_from(repeats).unwrap_or(0)),
    };
    let event = AuditEvent::builder("connector-inbound.refused")
        .actor(Actor::system())
        .target(Some(Target::new(
            "connector",
            connector.to_owned(),
            Some(connector.to_owned()),
        )))
        .details(&details)
        .build()
        .map_err(failed)?;
    let audit = emitter.audit().ok_or_else(|| failed("no audit queue"))?;
    let receipt = kn_audit::enqueue(audit, &mut tx, event).await.map_err(failed)?;
    emitter.outbox().commit(tx, vec![receipt]).await.map_err(failed)?;
    Ok(())
}
