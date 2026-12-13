//! The edge's report (spec p2/11 → Edge reports): `POST /internal/audit-events`. Best-effort by
//! design (Q5), so a bad item or a closed `intake` lane is skipped and counted and the answer stays
//! `204`. Only a storage failure answers `503`: groups already committed stay, and the identical
//! retry reuses each `audit_intake_key`.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_audit::catalog::{self, Lane};
use kn_audit::{ActorType, AuditEvent, AuditPayload, Intake, Scope, digest};
use kn_db::{TenantId, TenantScope, TenantTx};
use kn_service::is_internal_caller;
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;
use uuid::Uuid;

use super::{AuditState, scope_of, window_of};

/// The most items of one report.
pub const MAX_ITEMS: usize = 1000;

/// The producer core stamps on a report.
const EDGE: &str = "kn-edge";

/// What one `audit_intake_key` row counts toward `audit_storage_usage`: the key's columns.
pub(crate) const KEY_BYTES: i64 = 96;

const KEY: &str = "SELECT digest FROM audit_intake_key WHERE tenant_id = $1 AND event_id = $2";

const INSERT_KEY: &str = "INSERT INTO audit_intake_key (event_id, tenant_id, digest, window_id, phase, accepted_at) \
     VALUES ($1, $2, $3, $4, $5, now()) ON CONFLICT DO NOTHING RETURNING 1";

const DROP_KEY: &str = "DELETE FROM audit_intake_key WHERE tenant_id = $1 AND event_id = $2";

const FIRST_ACCEPTED: &str = "SELECT EXISTS(SELECT 1 FROM audit_intake_key \
     WHERE tenant_id = $1 AND window_id = $2 AND phase = 'first')";

const USAGE: &str = "INSERT INTO audit_storage_usage (tenant_id, stored_bytes, stored_rows, updated_at) \
     VALUES ($1, $2, $3, now()) ON CONFLICT (tenant_id) DO UPDATE SET \
     stored_bytes = audit_storage_usage.stored_bytes + $2, \
     stored_rows = audit_storage_usage.stored_rows + $3, updated_at = now()";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body<'a> {
    #[serde(borrow)]
    events: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Item<'a> {
    event_id: Uuid,
    event_type: String,
    tenant_id: Uuid,
    correlation_id: Option<String>,
    occurred_at: String,
    #[serde(borrow)]
    payload: &'a RawValue,
}

/// An item that passed every check but the key's.
struct Checked {
    id: Uuid,
    /// Binds the key to the item as the edge sent it, so an identical retry matches.
    digest: Vec<u8>,
    event: AuditEvent,
    window: Option<Uuid>,
    phase: Option<String>,
    payload: AuditPayload,
    details: Value,
    correlation: Option<String>,
    at: Timestamp,
}

/// The reason an item is skipped, or the item.
fn check(state: &AuditState, raw: &RawValue, item: &Item<'_>) -> Result<Checked, &'static str> {
    let entry = catalog::entry(&item.event_type).ok_or("type")?;
    if entry.scope != Scope::Tenant || !entry.produced_by(EDGE) || entry.lane != Some(Lane::Intake) {
        return Err("type");
    }
    let payload: AuditPayload = serde_json::from_str(item.payload.get()).map_err(|_| "schema")?;
    let details: Value = serde_json::from_str(payload.details.get()).map_err(|_| "schema")?;
    if !state.details.accepts(entry.name, &details) {
        return Err("schema");
    }
    let actor = &payload.actor;
    let observable = actor.actor_type == ActorType::User
        && actor.user_id.is_some()
        && actor.user_id == payload.user
        && payload.target.as_ref().is_some_and(|t| t.target_type == "route");
    if !observable {
        return Err("unobservable");
    }
    let at: Timestamp = item.occurred_at.parse().map_err(|_| "schema")?;
    let event = build(item, &payload, &details, at)?;
    let (window, phase) = window_of(&details);
    let digest = digest(EDGE, kn_audit::SCHEMA_VERSION, None, raw.get().as_bytes());
    Ok(Checked {
        id: item.event_id,
        digest: digest.as_bytes().to_vec(),
        event,
        window,
        phase,
        details,
        correlation: item.correlation_id.clone(),
        at,
        payload,
    })
}

fn build(item: &Item<'_>, payload: &AuditPayload, details: &Value, at: Timestamp) -> Result<AuditEvent, &'static str> {
    rebuild(&item.event_type, item.correlation_id.clone(), payload, details, at)
}

fn rebuild(
    event_type: &str,
    correlation: Option<String>,
    payload: &AuditPayload,
    details: &Value,
    at: Timestamp,
) -> Result<AuditEvent, &'static str> {
    AuditEvent::builder(event_type)
        .actor(payload.actor.clone())
        .user(payload.user)
        .target(payload.target.clone())
        .client(payload.client.clone())
        .correlation(correlation)
        .at(at)
        .details(details)
        .build()
        .map_err(|_| "schema")
}

/// Labels a closed summary whose window has no accepted first phase.
fn incomplete(checked: &Checked) -> Result<AuditEvent, &'static str> {
    let mut details = checked.details.clone();
    if let Some(coalescing) = details.get_mut("coalescing").and_then(Value::as_object_mut) {
        coalescing.insert("incomplete".to_owned(), Value::Bool(true));
    }
    rebuild(
        checked.event.entry().name,
        checked.correlation.clone(),
        &checked.payload,
        &details,
        checked.at,
    )
}

/// One tenant's group, in one `TenantTx`.
async fn enqueue_group(
    state: &AuditState,
    scope: &TenantScope,
    items: Vec<Checked>,
) -> Result<(), kn_audit::AuditError> {
    let tenant = scope.id().as_uuid();
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:audit/intake"))
        .await?;
    let mut pending = Vec::new();
    let mut keys = 0_i64;
    for item in items {
        if !state.queue.capacity().is_open(tenant, Lane::Intake) {
            state.metrics.rejected("budget");
            continue;
        }
        let known: Option<Vec<u8>> = sqlx::query_scalar(KEY)
            .bind(tenant)
            .bind(item.id)
            .fetch_optional(tx.conn())
            .await?;
        match known {
            Some(digest) if digest == item.digest => continue,
            Some(_) => {
                state.metrics.rejected("conflict");
                tracing::warn!(tenant = %tenant, event = %item.id, "audit intake: conflicting payload for a known event");
                continue;
            }
            None => {}
        }
        let event = labelled(&mut tx, &item).await?;
        let inserted: Option<i32> = sqlx::query_scalar(INSERT_KEY)
            .bind(item.id)
            .bind(tenant)
            .bind(item.digest.as_slice())
            .bind(item.window)
            .bind(item.phase.as_deref())
            .fetch_optional(tx.conn())
            .await?;
        if inserted.is_none() {
            state.metrics.rejected("conflict");
            tracing::warn!(tenant = %tenant, event = %item.id, "audit intake: a second event for one window phase");
            continue;
        }
        match kn_audit::enqueue_intake(&state.queue, &mut tx, item.id, event).await? {
            Intake::Accepted(receipt) => {
                pending.push(receipt);
                keys += 1;
            }
            Intake::Dropped => {
                state.metrics.rejected("budget");
                sqlx::query(DROP_KEY)
                    .bind(tenant)
                    .bind(item.id)
                    .execute(tx.conn())
                    .await?;
            }
        }
    }
    if keys > 0 {
        sqlx::query(USAGE)
            .bind(tenant)
            .bind(keys * KEY_BYTES)
            .bind(keys)
            .execute(tx.conn())
            .await?;
    }
    state.queue.outbox().commit(tx, pending).await?;
    Ok(())
}

async fn labelled(tx: &mut TenantTx<'_>, item: &Checked) -> Result<AuditEvent, kn_audit::AuditError> {
    if let (Some(window), Some("closed")) = (item.window, item.phase.as_deref()) {
        let first: bool = sqlx::query_scalar(FIRST_ACCEPTED)
            .bind(tx.tenant().as_uuid())
            .bind(window)
            .fetch_one(tx.conn())
            .await?;
        if !first {
            return incomplete(item).map_err(kn_audit::AuditError::Invalid);
        }
    }
    Ok(item.event.clone())
}

/// `POST /internal/audit-events`.
pub(crate) async fn report(State(state): State<AuditState>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(parsed) = serde_json::from_slice::<Body<'_>>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if parsed.events.is_empty() || parsed.events.len() > MAX_ITEMS {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut items = Vec::with_capacity(parsed.events.len());
    for raw in &parsed.events {
        let Ok(item) = serde_json::from_str::<Item<'_>>(raw.get()) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        items.push((*raw, item));
    }
    let mut groups: BTreeMap<Uuid, Vec<Checked>> = BTreeMap::new();
    for (raw, item) in &items {
        match check(&state, raw, item) {
            Ok(checked) => groups.entry(item.tenant_id).or_default().push(checked),
            Err(reason) => {
                state.metrics.rejected(reason);
                tracing::warn!(reason, event = %item.event_id, "audit intake: item skipped");
            }
        }
    }
    for (tenant, group) in groups {
        let count = group.len();
        let id = TenantId::from_uuid(tenant).ok();
        let scope = match id {
            Some(id) => match scope_of(&state.db, &state.tenants, id).await {
                Ok(scope) => scope,
                Err(e) => {
                    tracing::warn!(error = %e, "audit intake: tenant unreadable");
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
            },
            None => None,
        };
        let Some(scope) = scope else {
            for _ in 0..count {
                state.metrics.rejected("tenant");
            }
            tracing::warn!(tenant = %tenant, "audit intake: unknown tenant");
            continue;
        };
        if let Err(e) = enqueue_group(&state, &scope, group).await {
            tracing::warn!(tenant = %tenant, error = %e, "audit intake: group not committed");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod it;
