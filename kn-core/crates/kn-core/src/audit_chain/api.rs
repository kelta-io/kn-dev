//! The audit chain's routes (kn-dev spec p10/19 R27, R34, R36): `POST /api/audit-verifications`
//! and its reads, `POST /api/audit-exports` with its reads, the part fetch and the requester's
//! erasure, and the public signing keys. Each needs `VIEW_AUDIT` at the root; a verification or an
//! export also needs a signed-in session and is never an agent's act. The export's bytes are read
//! only here (`scans::audit_export_parts_are_read_only_by_their_routes`). **Security path.**

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::records::{Gate as _, Operation};
use core_authz::error::document;
use core_authz::{ApiError, AuthzState, RecordGate};
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{AuditExportCreated, AuditExportDownloaded};
use kn_db::TenantTx;
use kn_jobs::{JobQueue, NewJob, NodeContext};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use uuid::Uuid;

use super::{export, keys, verify_job};

/// `POST` and `GET` (the list).
pub const VERIFICATIONS_PATH: &str = "/{slug}/api/audit-verifications";
/// `GET` one.
pub const VERIFICATION_PATH: &str = "/{slug}/api/audit-verifications/{id}";
/// `POST` and `GET` (the list).
pub const EXPORTS_PATH: &str = "/{slug}/api/audit-exports";
/// `GET` one and `DELETE`.
pub const EXPORT_PATH: &str = "/{slug}/api/audit-exports/{id}";
/// `GET`: one part.
pub const PART_PATH: &str = "/{slug}/api/audit-exports/{id}/parts/{n}";
/// `GET`: the public keys.
pub const KEYS_PATH: &str = "/{slug}/api/audit-signing-keys";

/// The permission of every route (R21).
pub const VIEW_AUDIT: &str = "VIEW_AUDIT";
/// The refusal of a credential that is not a signed-in session.
pub const NEEDS_SESSION: &str = "AUDIT_NEEDS_SESSION";
/// A verification already running (R34).
pub const VERIFY_BUSY: &str = "AUDIT_VERIFICATION_BUSY";
/// An export past `audit.export.max-rows` (R36).
pub const EXPORT_TOO_LARGE: &str = "EXPORT_TOO_LARGE";
const LABEL_COLLECTION: &str = "audit-events";
const VERIFICATIONS: &str = "audit-verifications";
const EXPORTS: &str = "audit-exports";
const KEYS: &str = "audit-signing-keys";
const ROOT_ASSIGNMENT: &str = "SELECT id FROM org_assignment \
     WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1 AND status = 'ACTIVE'";

pub(super) fn database(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal(&error)
}

pub(super) fn not_found() -> ApiError {
    ApiError::not_found("No such resource")
}

pub(super) fn invalid(detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

pub(super) fn api(error: core_api::ApiError) -> ApiError {
    let retry = error.status() == StatusCode::SERVICE_UNAVAILABLE;
    let refused = ApiError::from(error);
    if retry { refused.with_retry_after(1) } else { refused }
}

/// R34, R36: a credential whose `amr` is `oidc`, not delegated.
pub(super) fn session(identity: &core_authz::records::Identity) -> Result<(), ApiError> {
    if identity.assertion_amr() != Some(kn_service::assertion::Amr::Oidc) || identity.is_delegated() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            NEEDS_SESSION,
            "Verifying, exporting and fetching the audit log need a signed-in session",
        ));
    }
    Ok(())
}

/// What a caller of a route is: the transaction, the actor, the user and the bound assignment.
pub(super) struct Admitted<'a> {
    pub(super) tx: TenantTx<'a>,
    pub(super) actor: core_metadata::Actor,
    pub(super) user: Uuid,
    pub(super) assignment: Option<Uuid>,
}

pub(super) async fn caller(
    records: &RecordsState<RecordGate>,
    head: &RequestHead,
) -> Result<core_authz::records::Identity, ApiError> {
    let identity = records.gate().identify(head).await.map_err(api)?;
    if !identity.has_user() {
        return Err(api(core_api::ApiError::no_credential()));
    }
    Ok(identity)
}

/// `VIEW_AUDIT` held by a user (R21), in the request's own transaction.
async fn admitted<'a>(
    records: &'a RecordsState<RecordGate>,
    identity: &'a core_authz::records::Identity,
    operation: Operation,
) -> Result<Admitted<'a>, ApiError> {
    admitted_for(records, identity, operation, VIEW_AUDIT).await
}

/// `permission` held by a user, in the request's own transaction.
pub(super) async fn admitted_for<'a>(
    records: &'a RecordsState<RecordGate>,
    identity: &'a core_authz::records::Identity,
    operation: Operation,
    permission: &str,
) -> Result<Admitted<'a>, ApiError> {
    let gate = records.gate();
    let scope = gate.scope(identity);
    let (mut tx, _) = gate
        .begin_write(records.db(), identity, scope, LABEL_COLLECTION, None, operation)
        .await
        .map_err(api)?;
    let caller = gate.caller(identity, &mut tx).await.map_err(api)?;
    if !gate.permission_result(&caller, permission).map_err(api)? {
        return Err(api(core_api::ApiError::forbidden(operation.action(), LABEL_COLLECTION)));
    }
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let core_metadata::Actor::User { user_id, .. } = &actor else {
        return Err(ApiError::forbidden("Only a user reads the audit chain"));
    };
    let user = *user_id;
    let assignment = gate.bound(identity).map(|(_, assignment)| assignment);
    Ok(Admitted {
        tx,
        actor,
        user,
        assignment,
    })
}

pub(super) fn parse_body(bytes: &[u8], kind: &str, allowed: &[&str]) -> Result<Map<String, Value>, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("The document has a resource object", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            format!("The resource is an {kind} resource"),
            "/data/type",
        ));
    }
    if data.contains_key("id") || data.contains_key("relationships") {
        return Err(invalid("A new resource has no id or relationships", "/data"));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(name) = attributes.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            format!("{kind} has no writable attribute {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    Ok(attributes)
}

pub(super) fn text(attrs: &Map<String, Value>, name: &str, max: usize) -> Result<Option<String>, ApiError> {
    match attrs.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= max => Ok(Some(s.clone())),
        _ => Err(invalid(
            format!("{name} is a string of at most {max} characters"),
            &format!("/data/attributes/{name}"),
        )),
    }
}

pub(super) fn number(attrs: &Map<String, Value>, name: &str, min: u64, max: u64) -> Result<Option<u64>, ApiError> {
    match attrs.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().filter(|n| (min..=max).contains(n)).map(Some).ok_or_else(|| {
            invalid(
                format!("{name} is an integer from {min} to {max}"),
                &format!("/data/attributes/{name}"),
            )
        }),
    }
}

pub(super) fn timestamp(attrs: &Map<String, Value>, name: &str) -> Result<Option<jiff::Timestamp>, ApiError> {
    text(attrs, name, 40)?
        .map(|s| {
            s.parse::<jiff::Timestamp>().map_err(|_| {
                invalid(
                    format!("{name} is an RFC 3339 time"),
                    &format!("/data/attributes/{name}"),
                )
            })
        })
        .transpose()
}

fn class_name(attrs: &Map<String, Value>) -> Result<Option<String>, ApiError> {
    let class = text(attrs, "class", 32)?;
    if let Some(class) = &class
        && !class
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(invalid("class is a retention class name", "/data/attributes/class"));
    }
    Ok(class)
}

/// The tenant setting `key` as a number.
pub(super) async fn setting(records: &RecordsState<RecordGate>, tx: &TenantTx<'_>, key: &str, default: u64) -> u64 {
    match records.settings().tenant(tx.tenant()).await {
        Ok(view) => view.u64_or(key, default),
        Err(_) => records.settings().platform().u64_or(key, default),
    }
}

async fn context(tx: &mut TenantTx<'_>, user: Uuid, assignment: Option<Uuid>) -> Result<NodeContext, ApiError> {
    let assignment = match assignment {
        Some(a) => a,
        None => sqlx::query_scalar::<_, Uuid>(ROOT_ASSIGNMENT)
            .bind(tx.tenant().as_uuid())
            .bind(user)
            .fetch_optional(tx.conn())
            .await
            .map_err(database)?
            .ok_or_else(|| ApiError::forbidden("The requester holds no assignment at the root"))?,
    };
    NodeContext::bound(tx, Some(assignment), Some(user), &core_org_tree::hop::HopCheck)
        .await
        .map_err(|e| ApiError::forbidden(&format!("The requester's context ended: {e}")))
}

fn wake(queue: &JobQueue) {
    queue.wake();
}

// ---------------------------------------------------------------------------------- verifications

type Row = (
    Uuid,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i32>,
    i64,
    i64,
    Option<Value>,
    String,
    Option<String>,
);

macro_rules! verification_columns {
    () => {
        "id, status, class, from_block, to_block, sample_rows, checked_blocks, checked_rows, \
     first_failure, to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
     to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
    };
}

fn verification_resource(row: Row) -> Value {
    let (id, status, class, from, to, sample, blocks, rows, failure, created, completed) = row;
    json!({
        "type": VERIFICATIONS,
        "id": id.to_string(),
        "attributes": {
            "status": status, "class": class, "fromBlock": from, "toBlock": to, "sampleRows": sample,
            "checkedBlocks": blocks, "checkedRows": rows, "firstFailure": failure,
            "createdAt": created, "completedAt": completed,
        },
        "links": {"self": format!("/api/{VERIFICATIONS}/{id}")},
    })
}

/// `POST /{slug}/api/audit-verifications` (R34): `201` with `status` `PENDING`.
pub(crate) async fn start_verification(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    head: RequestHead,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let attrs = parse_body(&bytes, VERIFICATIONS, &["class", "fromBlock", "toBlock", "sampleRows"])?;
    let class = class_name(&attrs)?;
    let from = number(&attrs, "fromBlock", 1, i64::MAX as u64)?;
    let to = number(&attrs, "toBlock", 1, i64::MAX as u64)?;
    if let (Some(from), Some(to)) = (from, to)
        && from > to
    {
        return Err(invalid("fromBlock is not after toBlock", "/data/attributes/fromBlock"));
    }
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never verifies the audit chain"));
    }
    session(&identity)?;
    let mut a = admitted(&records, &identity, Operation::Create).await?;
    let max_sample = setting(&records, &a.tx, "audit.verify.max-sample-rows", 100_000).await;
    let sample = number(&attrs, "sampleRows", 0, max_sample)?;
    let max_concurrent = setting(&records, &a.tx, "audit.verify.max-concurrent", 1).await;
    let tenant = a.tx.tenant().as_uuid();
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_verification WHERE tenant_id = $1 AND scope = 'tenant' AND status = 'PENDING'",
    )
    .bind(tenant)
    .fetch_one(a.tx.conn())
    .await
    .map_err(database)?;
    if u64::try_from(running).unwrap_or(0) >= max_concurrent {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            VERIFY_BUSY,
            "A verification is already running",
        ));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO audit_verification (id, tenant_id, scope, class, from_block, to_block, sample_rows, status, requested_by) \
         VALUES ($1, $2, 'tenant', $3, $4, $5, $6, 'PENDING', $7)",
    )
    .bind(id)
    .bind(tenant)
    .bind(&class)
    .bind(from.map(|n| n as i64))
    .bind(to.map(|n| n as i64))
    .bind(sample.map(|n| n as i32))
    .bind(a.user)
    .execute(a.tx.conn())
    .await
    .map_err(database)?;
    let context = context(&mut a.tx, a.user, a.assignment).await?;
    core_jobs::engine::queue()
        .enqueue(&mut a.tx, &context, NewJob::new(verify_job::KIND, json!({ "id": id })))
        .await
        .map_err(database)?;
    let row: Row = sqlx::query_as(concat!(
        "SELECT ",
        verification_columns!(),
        " FROM audit_verification WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_one(a.tx.conn())
    .await
    .map_err(database)?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(a.tx, Vec::new())
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    wake(&core_jobs::engine::queue());
    let mut response = document(StatusCode::CREATED, json!({ "data": verification_resource(row) }));
    if let Ok(value) = HeaderValue::from_str(&format!("/api/{VERIFICATIONS}/{id}")) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    Ok(response)
}

/// `GET /{slug}/api/audit-verifications/{id}`.
pub(crate) async fn one_verification(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let mut a = admitted(&records, &identity, Operation::Read).await?;
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT ",
        verification_columns!(),
        " FROM audit_verification WHERE tenant_id = $1 AND id = $2 AND scope = 'tenant'"
    ))
    .bind(a.tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.rollback().await.map_err(database)?;
    let row = row.ok_or_else(not_found)?;
    Ok(document(StatusCode::OK, json!({ "data": verification_resource(row) })))
}

pub(super) fn page_size(query: &HashMap<String, String>) -> i64 {
    query
        .get("page[size]")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(25)
        .clamp(1, 100)
}

/// `GET /{slug}/api/audit-verifications`: newest first.
pub(crate) async fn list_verifications(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let mut a = admitted(&records, &identity, Operation::Read).await?;
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT ",
        verification_columns!(),
        " FROM audit_verification WHERE tenant_id = $1 AND scope = 'tenant' \
         ORDER BY created_at DESC, id DESC LIMIT $2"
    ))
    .bind(a.tx.tenant().as_uuid())
    .bind(page_size(&query))
    .fetch_all(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.rollback().await.map_err(database)?;
    let data: Vec<Value> = rows.into_iter().map(verification_resource).collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

// -------------------------------------------------------------------------------------- exports

type ExportRow = (
    Uuid,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
    Uuid,
);

macro_rules! export_columns {
    () => {
        "id, status, error_code, class, \
     to_char(range_from AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
     to_char(range_to AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), block_count, row_count, \
     to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
     to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
     to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), requested_by"
    };
}

fn export_resource(row: ExportRow) -> Value {
    let (id, status, error, class, from, to, blocks, rows, created, completed, expires, by) = row;
    json!({
        "type": EXPORTS,
        "id": id.to_string(),
        "attributes": {
            "status": status, "errorCode": error, "class": class, "from": from, "to": to,
            "format": export::FORMAT, "blockCount": blocks, "rowCount": rows,
            "createdAt": created, "completedAt": completed, "expiresAt": expires, "requestedBy": by,
        },
        "links": {"self": format!("/api/{EXPORTS}/{id}")},
    })
}

/// `POST /{slug}/api/audit-exports` (R36): `201` `PENDING`; the bundle is built by the job.
pub(crate) async fn start_export(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let attrs = parse_body(&bytes, EXPORTS, &["class", "from", "to", "format"])?;
    let class = class_name(&attrs)?.unwrap_or_else(|| "default".to_owned());
    let from = timestamp(&attrs, "from")?;
    let to = timestamp(&attrs, "to")?;
    if let (Some(from), Some(to)) = (from, to)
        && from >= to
    {
        return Err(invalid("from is before to", "/data/attributes/from"));
    }
    if text(&attrs, "format", 40)?.is_some_and(|f| f != export::FORMAT) {
        return Err(invalid(
            format!("format is {}", export::FORMAT),
            "/data/attributes/format",
        ));
    }
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never exports the audit log"));
    }
    session(&identity)?;
    let mut a = admitted(&records, &identity, Operation::Create).await?;
    let tenant = a.tx.tenant().as_uuid();
    let max_rows = setting(&records, &a.tx, "audit.export.max-rows", 5_000_000).await;
    let (_, _, count) = export::range(&mut a.tx, &class, from, to).await.map_err(database)?;
    if u64::try_from(count).unwrap_or(0) > max_rows {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            EXPORT_TOO_LARGE,
            "The range holds more rows than one export takes; ask for a shorter range",
        ));
    }
    let id = Uuid::now_v7();
    let keep_days = setting(&records, &a.tx, "audit.export.keep-days", 7).await.clamp(1, 90);
    sqlx::query(
        "INSERT INTO audit_export (id, tenant_id, scope, class, range_from, range_to, format, status, requested_by, expires_at) \
         VALUES ($1, $2, 'tenant', $3, $4::timestamptz, $5::timestamptz, $6, 'PENDING', $7, now() + make_interval(days => $8::int))",
    )
    .bind(id)
    .bind(tenant)
    .bind(&class)
    .bind(from.map(|t| t.to_string()))
    .bind(to.map(|t| t.to_string()))
    .bind(export::FORMAT)
    .bind(a.user)
    .bind(i32::try_from(keep_days).unwrap_or(7))
    .execute(a.tx.conn())
    .await
    .map_err(database)?;
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an export needs the audit queue"))?;
    let correlation = request_id.to_string();
    let event = core_metadata::audit::builder("audit-export.created", &a.actor, Some(&correlation), None)
        .target(Some(AuditTarget::new(EXPORTS, id.to_string(), None)))
        .details(&AuditExportCreated {
            export_id: id,
            class: Some(class.clone()),
            from: from.map(|t| t.to_string()),
            to: to.map(|t| t.to_string()),
            format: export::FORMAT.to_owned(),
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(&mut a.tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    let context = context(&mut a.tx, a.user, a.assignment).await?;
    core_jobs::engine::queue()
        .enqueue(&mut a.tx, &context, NewJob::new(export::KIND, json!({ "id": id })))
        .await
        .map_err(database)?;
    let row: ExportRow = sqlx::query_as(concat!(
        "SELECT ",
        export_columns!(),
        " FROM audit_export WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_one(a.tx.conn())
    .await
    .map_err(database)?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(a.tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    wake(&core_jobs::engine::queue());
    let mut response = document(StatusCode::CREATED, json!({ "data": export_resource(row) }));
    if let Ok(value) = HeaderValue::from_str(&format!("/api/{EXPORTS}/{id}")) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    Ok(response)
}

/// The export `id` of the requester, `404` for anyone else (R36).
async fn own_export(tx: &mut TenantTx<'_>, user: Uuid, id: Uuid) -> Result<ExportRow, ApiError> {
    let row: Option<ExportRow> = sqlx::query_as(concat!(
        "SELECT ",
        export_columns!(),
        " FROM audit_export WHERE tenant_id = $1 AND id = $2 AND scope = 'tenant' FOR UPDATE"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await
    .map_err(database)?;
    match row {
        Some(row) if row.11 == user => Ok(row),
        _ => Err(not_found()),
    }
}

/// `GET /{slug}/api/audit-exports/{id}`: the requester's own.
pub(crate) async fn one_export(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let mut a = admitted(&records, &identity, Operation::Read).await?;
    let row = own_export(&mut a.tx, a.user, id).await;
    a.tx.rollback().await.map_err(database)?;
    Ok(document(StatusCode::OK, json!({ "data": export_resource(row?) })))
}

/// `GET /{slug}/api/audit-exports`: the requester's own, newest first.
pub(crate) async fn list_exports(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let mut a = admitted(&records, &identity, Operation::Read).await?;
    let rows: Vec<ExportRow> = sqlx::query_as(concat!(
        "SELECT ",
        export_columns!(),
        " FROM audit_export WHERE tenant_id = $1 AND scope = 'tenant' AND requested_by = $2 \
         ORDER BY created_at DESC, id DESC LIMIT $3"
    ))
    .bind(a.tx.tenant().as_uuid())
    .bind(a.user)
    .bind(page_size(&query))
    .fetch_all(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.rollback().await.map_err(database)?;
    let data: Vec<Value> = rows.into_iter().map(export_resource).collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/audit-exports/{id}/parts/{n}`: one stored part (R36), audited before the body.
pub(crate) async fn part(
    State(records): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id, n)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let n: i32 = n.parse().ok().filter(|n| *n >= 1).ok_or_else(not_found)?;
    session(&identity)?;
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never fetches an audit export"));
    }
    let mut a = admitted(&records, &identity, Operation::Read).await?;
    let row = own_export(&mut a.tx, a.user, id).await?;
    if row.1 != "COMPLETE" {
        return Err(not_found());
    }
    let stored: Option<(String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT name, media_type, bytes FROM audit_export_part WHERE tenant_id = $1 AND export_id = $2 AND n = $3",
    )
    .bind(a.tx.tenant().as_uuid())
    .bind(id)
    .bind(n)
    .fetch_optional(a.tx.conn())
    .await
    .map_err(database)?;
    let (name, media_type, bytes) = stored.ok_or_else(not_found)?;
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an export fetch needs the audit queue"))?;
    let correlation = request_id.to_string();
    let event = core_metadata::audit::builder("audit-export.downloaded", &a.actor, Some(&correlation), None)
        .target(Some(AuditTarget::new(EXPORTS, id.to_string(), None)))
        .details(&AuditExportDownloaded {
            export_id: id,
            part: u32::try_from(n).unwrap_or(0),
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(&mut a.tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(a.tx, pending)
        .await
        .map_err(database)?;
    let mut response = Response::new(Body::from(bytes.clone()));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&media_type).map_err(database)?,
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&crate::documents::read::disposition(&name)).map_err(database)?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(response)
}

/// `DELETE /{slug}/api/audit-exports/{id}` (R36): the requester erases the bundle, `204`.
pub(crate) async fn delete_export(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    session(&identity)?;
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never erases an audit export"));
    }
    let mut a = admitted(&records, &identity, Operation::Delete).await?;
    let row = own_export(&mut a.tx, a.user, id).await?;
    if row.1 == "ERASED" {
        return Err(not_found());
    }
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an export erase needs the audit queue"))?;
    let pending = export::erase_in(
        audit,
        &mut a.tx,
        id,
        "deleted",
        Some((&a.actor, &request_id.to_string())),
    )
    .await
    .map_err(|e| database(&*e))?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(a.tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

// ----------------------------------------------------------------------------------- the keys

/// `GET /{slug}/api/audit-signing-keys` (R27): the public halves, for any caller with `VIEW_AUDIT`.
pub(crate) async fn list_keys(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let a = admitted(&records, &identity, Operation::Read).await?;
    a.tx.rollback().await.map_err(database)?;
    let rows = keys::public_keys(records.db()).await.map_err(database)?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|k| {
            json!({
                "type": KEYS,
                "id": k.kid,
                "attributes": {
                    "publicJwk": k.public_jwk, "state": k.state,
                    "createdAt": k.created_at.to_string(), "retiredAt": k.retired_at.map(|t| t.to_string()),
                },
            })
        })
        .collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}
