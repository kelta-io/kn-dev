//! The tier admin API (kn-dev spec p2/06 → Tier admin API, C9; kn-protocol
//! `openapi/core/tiers.yaml`): platform admins read and write the `tier` rows under
//! `/api/admin/tiers`. A tier's id is its code.
//!
//! The grant is checked before the body is read (`403` `Platform admin required`). Writes run in
//! one `PlatformTx` labelled `tiers-write`, enqueue the platform `ConfigChanged` of `tiers` (and
//! of `setting-platform-values` for the tier values a delete removes), are echoed to this
//! process's config handlers, and write one `security` line. A tier a tenant's edition or the
//! effective `tenancy.default-tier` names cannot be deleted (`409` `TIER_IN_USE`, spec §5 Q3).

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use kn_db::{ExportGuardMode, PlatformTx};
use kn_jsonapi::{Document, Policy, QueryParams, Rendered, Resource, Source};
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use kn_service::Routes;
use kn_settings::{DEFAULT_TIER_KEY, SETTING_PLATFORM_VALUES, TIERS};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::{ApiState, Call, Errors, NONE, RequestHead, error, invalid_payload, platform_admin, unavailable};

/// The label of the tier writes' platform transaction.
pub const WRITE_TX: &str = "tiers-write";

/// The label of the tier reads' platform transaction.
pub const READ_TX: &str = "tiers-read";

/// The error code of a delete refused while a tier is in use.
pub const TIER_IN_USE: &str = "TIER_IN_USE";

/// The list takes no query parameter: a handful of rows, not paged.
const LIST: Policy = Policy::NONE;

/// The routes on `routes`.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/admin/tiers", &LIST, list)
        .post_api("/{slug}/api/admin/tiers", &NONE, create)
        .get_api("/{slug}/api/admin/tiers/{code}", &NONE, get)
        .patch_api("/{slug}/api/admin/tiers/{code}", &NONE, update)
        .delete_api("/{slug}/api/admin/tiers/{code}", &NONE, delete)
}

/// A code as written: trimmed and upper-cased (spec p1/04 write check 5).
fn code_of(raw: &str) -> String {
    raw.trim().to_uppercase()
}

/// Whether `code` follows `^[A-Z][A-Z0-9_]{0,63}$`.
fn code_is_valid(code: &str) -> bool {
    let mut chars = code.chars();
    code.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn tier_not_found(call: &Call, code: &str) -> Errors {
    call.fail(error(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        format!("Tier '{code}' not found"),
    ))
}

fn db_failed(call: &Call, cause: &dyn std::fmt::Display) -> Errors {
    tracing::warn!(%cause, "tiers");
    call.fail(unavailable("Tiers are not available; try again"))
}

fn resource(call: &Call, code: &str, label: &str) -> Result<Value, Errors> {
    call.rendered(
        Resource::new(TIERS, code)
            .attribute("code", json!(code))
            .attribute("label", json!(label))
            .self_link(call.links().path(&["admin", TIERS, code]))
            .build(),
    )
}

fn security(call: &Call, action: &str, code: &str) {
    tracing::info!(
        target: "security",
        action,
        actor_tenant_id = %call.principal.tenant.id().as_uuid(),
        actor_user_id = %call.principal.user_id,
        tier = code,
        "platform action"
    );
}

type Row = (Uuid, String, String);

async fn read(state: &ApiState, code: Option<&str>) -> Result<Vec<Row>, sqlx::Error> {
    let db = state.service.db();
    let mut tx = db
        .begin_platform(READ_TX)
        .await
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    let rows: Vec<Row> =
        sqlx::query_as("SELECT id, code, label FROM tier WHERE $1::text IS NULL OR code = $1 ORDER BY code")
            .bind(code)
            .fetch_all(tx.conn())
            .await?;
    tx.commit().await.map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    Ok(rows)
}

async fn list(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    _query: QueryParams,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let rows = read(&state, None).await.map_err(|e| db_failed(&call, &e))?;
    let items = rows
        .iter()
        .map(|(_, code, label)| resource(&call, code, label))
        .collect::<Result<Vec<_>, _>>()?;
    let mut links = Map::new();
    links.insert("self".into(), json!(call.links().path(&["admin", TIERS])));
    call.document(StatusCode::OK, Document::collection(items).links(links))
}

async fn get(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, code)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let code = code_of(&code);
    let rows = read(&state, Some(&code)).await.map_err(|e| db_failed(&call, &e))?;
    let Some((_, code, label)) = rows.first() else {
        return Err(tier_not_found(&call, &code));
    };
    let data = resource(&call, code, label)?;
    call.document(StatusCode::OK, Document::resource(data))
}

/// The attributes of a `tiers` document; `id` on update.
fn attributes(call: &Call, body: &Bytes, id: Option<&str>) -> Result<Map<String, Value>, Errors> {
    let document: Value = serde_json::from_slice(body).map_err(|_| {
        call.fail(error(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "Request body is missing or could not be parsed as JSON",
        ))
    })?;
    let Some(Value::Object(data)) = document.get("data") else {
        return Err(call.fail(invalid_payload(
            "Request body must be a JSON:API document with a data object",
            "/data",
        )));
    };
    match data.get("type").and_then(Value::as_str) {
        Some(TIERS) => {}
        Some(sent) => {
            return Err(call.fail(
                error(
                    StatusCode::CONFLICT,
                    "TYPE_CONFLICT",
                    format!("Resource type '{sent}' does not match '{TIERS}'"),
                )
                .with_source(Source::Pointer("/data/type".into())),
            ));
        }
        None => return Err(call.fail(invalid_payload("data.type is required", "/data/type"))),
    }
    match (id, data.get("id")) {
        (None, None) => {}
        (None, Some(_)) => {
            return Err(call.fail(
                error(
                    StatusCode::FORBIDDEN,
                    "CLIENT_ID_UNSUPPORTED",
                    "A tier's id is its code; send attributes.code and no data.id",
                )
                .with_source(Source::Pointer("/data/id".into())),
            ));
        }
        (Some(id), Some(Value::String(sent))) if code_of(sent) == id => {}
        (Some(id), Some(Value::String(sent))) => {
            return Err(call.fail(
                error(
                    StatusCode::CONFLICT,
                    "ID_CONFLICT",
                    format!("Resource id '{sent}' does not match '{id}'"),
                )
                .with_source(Source::Pointer("/data/id".into())),
            ));
        }
        (Some(_), _) => return Err(call.fail(invalid_payload("data.id is required", "/data/id"))),
    }
    match data.get("attributes") {
        Some(Value::Object(attributes)) => Ok(attributes.clone()),
        None => Ok(Map::new()),
        Some(_) => Err(call.fail(invalid_payload("data.attributes must be an object", "/data/attributes"))),
    }
}

/// A label: a string of 1 to 200 characters.
fn label_of(call: &Call, attributes: &Map<String, Value>) -> Result<Option<String>, Errors> {
    match attributes.get("label") {
        None => Ok(None),
        Some(Value::String(label)) if (1..=200).contains(&label.trim().chars().count()) => {
            Ok(Some(label.trim().to_owned()))
        }
        Some(_) => Err(call.fail(
            error(StatusCode::BAD_REQUEST, "length", "label must be 1 to 200 characters")
                .with_source(Source::Pointer("/data/attributes/label".into())),
        )),
    }
}

/// Enqueues one platform `ConfigChanged` of `resource` in `tx`.
async fn emit(
    state: &ApiState,
    call: &Call,
    tx: &mut PlatformTx<'_>,
    resource: &str,
    record_id: Uuid,
    change: ConfigChange,
    changed_fields: Vec<String>,
) -> Result<PendingReceipt, Errors> {
    let context = EventContext {
        correlation_id: Some(call.request.request_id.clone()),
        user_id: Some(call.principal.user_id),
        org_node: None,
    };
    let event = ConfigChanged {
        collection: resource.to_owned(),
        record_id,
        change,
        version: None,
        changed_fields,
        parents: BTreeMap::new(),
    };
    emit_platform_config_changed(
        state.service.pipeline().emitter(),
        tx,
        EventScope::Platform,
        &context,
        event,
    )
    .await
    .map_err(|e| db_failed(call, &e))
}

/// Commits `tx` with `pending`, then echoes the receipts to this process's handlers.
async fn commit(state: &ApiState, call: &Call, tx: PlatformTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), Errors> {
    let receipts = state
        .service
        .pipeline()
        .emitter()
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| db_failed(call, &e))?;
    for receipt in &receipts {
        if let Err(error) = state.service.dispatcher().echo(receipt).await {
            tracing::warn!(%error, "local echo of a tier write failed");
        }
    }
    Ok(())
}

async fn create(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let attributes = attributes(&call, &body, None)?;
    if let Some(name) = attributes.keys().find(|k| !["code", "label"].contains(&k.as_str())) {
        return Err(call.fail(invalid_payload(
            format!("'{name}' is not an attribute of a tier"),
            &format!("/data/attributes/{name}"),
        )));
    }
    let code = match attributes.get("code") {
        Some(Value::String(raw)) => code_of(raw),
        None => return Err(call.fail(invalid_payload("code is required", "/data/attributes/code"))),
        Some(_) => String::new(),
    };
    if !code_is_valid(&code) {
        return Err(call.fail(
            error(
                StatusCode::BAD_REQUEST,
                "pattern",
                "code must match ^[A-Z][A-Z0-9_]{0,63}$ after trimming and upper-casing",
            )
            .with_source(Source::Pointer("/data/attributes/code".into())),
        ));
    }
    let Some(label) = label_of(&call, &attributes)? else {
        return Err(call.fail(invalid_payload("label is required", "/data/attributes/label")));
    };
    let mut tx = state
        .service
        .db()
        .begin_platform(WRITE_TX)
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let id = Uuid::now_v7();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO tier (id, code, label, updated_at) VALUES ($1, $2, $3, now()) \
         ON CONFLICT (code) DO NOTHING RETURNING id",
    )
    .bind(id)
    .bind(&code)
    .bind(&label)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| db_failed(&call, &e))?;
    if inserted.is_none() {
        let _ = tx.rollback().await;
        return Err(call.fail(
            error(
                StatusCode::CONFLICT,
                "DUPLICATE",
                format!("Tier '{code}' already exists"),
            )
            .with_source(Source::Pointer("/data/attributes/code".into())),
        ));
    }
    let pending = emit(&state, &call, &mut tx, TIERS, id, ConfigChange::Created, Vec::new()).await?;
    commit(&state, &call, tx, vec![pending]).await?;
    security(&call, "tier.create", &code);
    let data = resource(&call, &code, &label)?;
    let location = data["links"]["self"].as_str().unwrap_or_default().to_owned();
    let mut response = call.document(StatusCode::CREATED, Document::resource(data))?;
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

async fn update(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, code)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let code = code_of(&code);
    let attributes = attributes(&call, &body, Some(&code))?;
    for (name, value) in &attributes {
        match name.as_str() {
            "label" => {}
            "code" if value.as_str().map(code_of).as_deref() == Some(code.as_str()) => {}
            "code" => {
                return Err(call.fail(
                    error(StatusCode::BAD_REQUEST, "immutable", "A tier's code cannot change")
                        .with_source(Source::Pointer("/data/attributes/code".into())),
                ));
            }
            other => {
                return Err(call.fail(invalid_payload(
                    format!("'{other}' is not an attribute of a tier"),
                    &format!("/data/attributes/{other}"),
                )));
            }
        }
    }
    let label = label_of(&call, &attributes)?;
    let mut tx = state
        .service
        .db()
        .begin_platform(WRITE_TX)
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let row: Option<Row> = sqlx::query_as(
        "UPDATE tier SET label = COALESCE($2, label), updated_at = CASE WHEN $2 IS NULL THEN updated_at ELSE now() END \
         WHERE code = $1 RETURNING id, code, label",
    )
    .bind(&code)
    .bind(label.as_deref())
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| db_failed(&call, &e))?;
    let Some((id, code, label_now)) = row else {
        let _ = tx.rollback().await;
        return Err(tier_not_found(&call, &code));
    };
    if label.is_some() {
        let pending = emit(
            &state,
            &call,
            &mut tx,
            TIERS,
            id,
            ConfigChange::Updated,
            vec!["label".to_owned()],
        )
        .await?;
        commit(&state, &call, tx, vec![pending]).await?;
        security(&call, "tier.update", &code);
    } else {
        let _ = tx.rollback().await;
    }
    let data = resource(&call, &code, &label_now)?;
    call.document(StatusCode::OK, Document::resource(data))
}

async fn delete(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, code)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let code = code_of(&code);
    let mut tx = state
        .service
        .db()
        .begin_platform(WRITE_TX)
        .await
        .map_err(|e| db_failed(&call, &e))?;
    tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[])
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tier WHERE code = $1 FOR UPDATE")
        .bind(&code)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let Some(id) = id else {
        let _ = tx.rollback().await;
        return Err(tier_not_found(&call, &code));
    };
    // Spec p1/06 X9: a read of the tenant list, in this `PlatformTx`. Any status counts: a
    // suspended tenant comes back.
    let tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant WHERE upper(btrim(edition)) = $1")
        .bind(&code)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let default_tier = state
        .service
        .settings()
        .platform()
        .get::<String>(DEFAULT_TIER_KEY)
        .is_ok_and(|tier| code_of(&tier) == code);
    if tenants > 0 || default_tier {
        let _ = tx.rollback().await;
        return Err(call.fail(
            error(
                StatusCode::CONFLICT,
                TIER_IN_USE,
                format!("Tier '{code}' is in use; move its tenants to another tier first"),
            )
            .with_meta("tenants", json!(tenants))
            .with_meta("defaultTier", json!(default_tier)),
        ));
    }
    let values: Vec<Uuid> = sqlx::query_scalar("DELETE FROM setting_platform_value WHERE tier_id = $1 RETURNING id")
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| db_failed(&call, &e))?;
    sqlx::query("DELETE FROM tier WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(|e| db_failed(&call, &e))?;
    let mut pending = Vec::new();
    for value in values {
        pending.push(
            emit(
                &state,
                &call,
                &mut tx,
                SETTING_PLATFORM_VALUES,
                value,
                ConfigChange::Deleted,
                Vec::new(),
            )
            .await?,
        );
    }
    pending.push(emit(&state, &call, &mut tx, TIERS, id, ConfigChange::Deleted, Vec::new()).await?);
    commit(&state, &call, tx, pending).await?;
    security(&call, "tier.delete", &code);
    Ok(Rendered::no_content().into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(code_of("  free "), "FREE");
        assert!(code_is_valid("ACC_P206_1"));
        for bad in ["1ST", "WITH SPACE", "DASH-ED", "", &"A".repeat(65)] {
            assert!(!code_is_valid(bad), "{bad}");
        }
    }
}
