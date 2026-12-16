//! A user's cancel of a flow run cancels the `PENDING` connector requests its tasks await
//! (kn-dev spec p10/16 R26): `CANCELLED`, the vendor is not told, with the request's two events.
//! A run that ends by itself does the same in the engine (`ConnectorTool::cancel`); this is the
//! other way a run ends, a `PATCH` of `status: CANCELLED` on `flow-runs`, which the engine's
//! finish does not see. The hook runs in the cancel's own transaction, so a refused cancel leaves
//! the requests as they were.

use core_metadata::WriteError;
use core_metadata::hooks::{EffectHook, HookContext};
use core_metadata::store::{Record, Tx};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::Value;
use uuid::Uuid;

/// The hook's name in the binding snapshot.
pub const NAME: &str = "connector-run-cancel";

/// The effect hook on `flow-runs`.
pub struct CancelAwaited;

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

impl EffectHook for CancelAwaited {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let cancelled = text(stored, "status") == Some("CANCELLED")
                && previous.is_some_and(|p| text(p, "status") != Some("CANCELLED"));
            let Some(run) = text(stored, "id").and_then(|id| Uuid::parse_str(id).ok()) else {
                return Ok(Vec::new());
            };
            let Tx::Tenant(tx) = tx else {
                return Ok(Vec::new());
            };
            if !cancelled {
                return Ok(Vec::new());
            }
            let awaited: Vec<Uuid> = sqlx::query_scalar(
                "WITH RECURSIVE below AS ( \
                     SELECT id FROM flow_run WHERE tenant_id = $1 AND id = $2 \
                     UNION ALL \
                     SELECT r.id FROM flow_run r JOIN below b ON r.parent_run_id = b.id WHERE r.tenant_id = $1) \
                 SELECT id FROM connector_request \
                 WHERE tenant_id = $1 AND caller_kind = 'flow' AND awaited AND status = 'PENDING' \
                   AND caller IN (SELECT id::text FROM below)",
            )
            .bind(tx.tenant().as_uuid())
            .bind(run)
            .fetch_all(tx.conn())
            .await
            .map_err(|e| WriteError::Internal(format!("awaited connector requests: {e}")))?;
            if !awaited.is_empty() {
                super::flow_tool::cancel_requests(context.emitter, tx, &awaited)
                    .await
                    .map_err(|e| WriteError::Internal(format!("cancel awaited connector requests: {e}")))?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}
