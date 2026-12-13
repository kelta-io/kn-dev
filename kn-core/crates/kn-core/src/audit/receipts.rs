//! The receipt lookup (spec p2/11 → Durable transfer): `POST /internal/audit-receipts/lookup`, and
//! the same read for core's own pending pass. It reads and writes nothing else: `STORED` is only a
//! committed writer receipt with this tenant, producer, event and digest.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_audit::receipts::{
    LookupAnswer, LookupItem, LookupRequest, LookupResponse, MAX_ITEMS, ReceiptState, StorageAnswer, parse_digest,
};
use kn_audit::{Digest, StorageState};
use kn_db::{Db, PlatformTx, TenantId, TenantScope};
use kn_service::is_internal_caller;
use kn_settings::Settings;
use uuid::Uuid;

use super::{AuditState, capacity, scope_of};

const RECEIPTS: &str = "SELECT event_id, digest FROM audit_receipt \
     WHERE tenant_id = $1 AND event_id = ANY($2) AND ($3::text IS NULL OR producer = $3)";

const PLATFORM_RECEIPTS: &str = "SELECT event_id, digest FROM platform_audit_receipt WHERE event_id = ANY($1)";

/// The label of the platform read.
const PLATFORM_LOOKUP_TX: &str = "audit-receipt-lookup";

fn states(asked: &[(Uuid, Digest)], found: &[(Uuid, Vec<u8>)]) -> HashMap<Uuid, ReceiptState> {
    let found: HashMap<Uuid, &[u8]> = found.iter().map(|(id, digest)| (*id, digest.as_slice())).collect();
    asked
        .iter()
        .map(|(id, digest)| {
            let stored = found.get(id).is_some_and(|bytes| *bytes == digest.as_bytes());
            (
                *id,
                if stored {
                    ReceiptState::Stored
                } else {
                    ReceiptState::Missing
                },
            )
        })
        .collect()
}

/// `asked`'s states and the tenant's storage states. `producer` is the source asking; core's own
/// pass holds kn-edge's events too, so it passes `None`: the digest binds the producer anyway.
pub(crate) async fn read(
    db: &Db,
    settings: &Settings,
    scope: &TenantScope,
    asked: &[(Uuid, Digest)],
    producer: Option<&str>,
) -> Result<(HashMap<Uuid, ReceiptState>, StorageState, u64), ReadError> {
    let view = settings
        .tenant(scope.id())
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    let ids: Vec<Uuid> = asked.iter().map(|(id, _)| *id).collect();
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit/receipts"))
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    let found: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(RECEIPTS)
        .bind(scope.id().as_uuid())
        .bind(&ids)
        .bind(producer)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    let stored = capacity::stored_bytes(&mut tx)
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    tx.rollback().await.map_err(|e| ReadError(e.to_string()))?;
    Ok((states(asked, &found), capacity::storage_state(stored, &view), stored))
}

/// The states of platform events.
pub(crate) async fn read_platform(db: &Db, asked: &[(Uuid, Digest)]) -> Result<HashMap<Uuid, ReceiptState>, ReadError> {
    let ids: Vec<Uuid> = asked.iter().map(|(id, _)| *id).collect();
    let mut tx: PlatformTx<'_> = db
        .begin_platform(PLATFORM_LOOKUP_TX)
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    let found: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(PLATFORM_RECEIPTS)
        .bind(&ids)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ReadError(e.to_string()))?;
    tx.rollback().await.map_err(|e| ReadError(e.to_string()))?;
    Ok(states(asked, &found))
}

/// A lookup that could not be read: `503`, and the source retries identically.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ReadError(String);

/// Each item's id and digest; `None` when one is not 64 lower-case hex digits.
pub(crate) fn parsed(items: &[LookupItem]) -> Option<Vec<(Uuid, Digest)>> {
    items
        .iter()
        .map(|item| parse_digest(&item.digest).map(|digest| (item.event_id, digest)))
        .collect()
}

/// `POST /internal/audit-receipts/lookup`.
pub(crate) async fn lookup(State(state): State<AuditState>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(request) = serde_json::from_slice::<LookupRequest>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if request.items.len() > MAX_ITEMS || request.source.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(asked) = parsed(&request.items) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(tenant) = TenantId::from_uuid(request.tenant_id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let scope = match scope_of(&state.db, &state.tenants, tenant).await {
        Ok(Some(scope)) => scope,
        Ok(None) => return StatusCode::BAD_REQUEST.into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "audit receipt lookup: tenant unreadable");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    match read(&state.db, &state.settings, &scope, &asked, Some(&request.source)).await {
        Ok((found, storage, _)) => {
            let items = asked
                .iter()
                .map(|(id, _)| LookupAnswer {
                    event_id: *id,
                    state: found.get(id).copied().unwrap_or(ReceiptState::Missing),
                })
                .collect();
            axum::Json(LookupResponse {
                items,
                storage: StorageAnswer {
                    at_watermark: storage.at_watermark,
                    past_containment_margin: storage.past_margin,
                },
            })
            .into_response()
        }
        Err(e) => {
            tracing::warn!(error = %e, "audit receipt lookup failed");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

#[cfg(test)]
mod it;
