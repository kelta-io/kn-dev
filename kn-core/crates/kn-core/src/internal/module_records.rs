//! `POST /internal/tenants/{tenantId}/module-records/{collection}/lookups` and `…/upserts`
//! (kn-dev spec p5/13 C24): core's record routes for native distribution modules.
//! **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! A native platform module has no install principal and no `Kn-Access-Token`, so it cannot use
//! the record API; these routes let it read and write the records of a collection core's package
//! marks `nativeWrite`, and only the fields listed there. `KN_INTERNAL_TOKEN` opens them and
//! names no caller (spec p5/13 D5): the restriction is on what can be written, and every write
//! runs core's record pipeline in one `TenantTx` as [`PlatformWriter::NATIVE_MODULE`]
//! (validation, unique fields, the listed `systemMaintained` fields, record events through the
//! outbox) with one `module-record.written` audit entry whose `provenance` is
//! `module:<nativeWrite.module>`. Grants and field grants do not apply, as to every platform
//! writer.
//!
//! Checks, in order: the token (`401`, no body); the collection declares `nativeWrite` (`403
//! NATIVE_WRITE_NOT_DECLARED`; an unknown collection too, so the answer names none); the body
//! (`400 INVALID_PAYLOAD`: a JSON object of the route's members, no other); every named field is
//! listed (`422 FIELD_NOT_NATIVE`, its pointer); the tenant is `ACTIVE` (`404 TENANT_NOT_FOUND`).
//! Answers are plain JSON with `Cache-Control: no-store`; errors are JSON:API error documents.
//! No body is logged.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Pipeline, PlatformWriter, Request, WriteError, audit};
use core_model::{Collection, NativeWrite};
use core_tenancy::registry::TenantRegistry;
use kn_config::Secret;
use kn_db::{Db, TenantId, TenantTx};
use kn_outbox::PendingReceipt;
use kn_service::is_internal_caller;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The lookup route.
pub const LOOKUPS_PATH: &str = "/internal/tenants/{tenantId}/module-records/{collection}/lookups";
/// The upsert route.
pub const UPSERTS_PATH: &str = "/internal/tenants/{tenantId}/module-records/{collection}/upserts";

/// The most records a lookup answers.
pub const MAX_LOOKUP_RECORDS: usize = 10;
/// The largest body either route reads.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// `403`: the collection does not declare `nativeWrite`.
pub const NATIVE_WRITE_NOT_DECLARED: &str = "NATIVE_WRITE_NOT_DECLARED";
/// `422`: a named field is not one of `nativeWrite.fields`.
pub const FIELD_NOT_NATIVE: &str = "FIELD_NOT_NATIVE";
/// `409`: the match names more than one record.
pub const AMBIGUOUS_MATCH: &str = "AMBIGUOUS_MATCH";
/// `400`: the body is not the route's object.
pub const INVALID_PAYLOAD: &str = "INVALID_PAYLOAD";

/// The audit event of a write.
pub const WRITTEN_EVENT: &str = "module-record.written";

const NATIVE: Actor = Actor::Platform(PlatformWriter::NATIVE_MODULE);

/// The routes' state.
#[derive(Clone)]
pub struct ModuleRecords {
    db: Db,
    pipeline: Pipeline,
    tenants: TenantRegistry,
    token: Secret<String>,
}

impl std::fmt::Debug for ModuleRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleRecords").finish_non_exhaustive()
    }
}

impl ModuleRecords {
    /// The routes on `db` and `pipeline`, the tenant write pipeline.
    pub fn new(db: Db, pipeline: Pipeline, tenants: TenantRegistry, token: Secret<String>) -> Self {
        Self {
            db,
            pipeline,
            tenants,
            token,
        }
    }
    /// The database the routes write (kn-dev spec p5/03 C9's stamp writes it too).
    pub(crate) fn db(&self) -> &Db {
        &self.db
    }
    /// The tenant write pipeline (kn-dev spec p5/11's portal-signup routes write `users` with it).
    pub(crate) fn pipeline(&self) -> &Pipeline {
        &self.pipeline
    }
}

/// `{field, value}`: the lookup's body, and an upsert's `match`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Match {
    pub(crate) field: String,
    pub(crate) value: Value,
}

/// `widen.when`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct When {
    pub(crate) field: String,
    #[serde(rename = "in")]
    pub(crate) values: Vec<Value>,
}

/// `widen`: the stored record's `when.field` is one of `when.in` → `set` is written.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Widen {
    pub(crate) when: When,
    pub(crate) set: Map<String, Value>,
}

/// The upsert's body.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Upsert {
    #[serde(rename = "match")]
    pub(crate) matching: Match,
    pub(crate) create: Map<String, Value>,
    #[serde(default)]
    pub(crate) widen: Option<Widen>,
}

/// What an upsert did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Outcome {
    Created,
    Unchanged,
    Widened,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Unchanged => "unchanged",
            Outcome::Widened => "widened",
        }
    }
}

/// The body as `T`: a JSON object of the route's members and no other.
pub(crate) fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, ApiError> {
    let invalid = |detail: &str| ApiError::at(StatusCode::BAD_REQUEST, INVALID_PAYLOAD, detail, "");
    if body.len() > MAX_BODY_BYTES {
        return Err(invalid("The body is too large"));
    }
    serde_json::from_slice(body).map_err(|_| invalid("The body is not the route's JSON object"))
}

/// The collection when it declares `nativeWrite` (`403` otherwise, an unknown name included).
pub(crate) fn native<'r>(pipeline: &'r Pipeline, name: &str) -> Result<(&'r Collection, &'r NativeWrite), ApiError> {
    pipeline
        .registry()
        .get(name)
        .and_then(|collection| collection.spec.native_write.as_ref().map(|native| (collection, native)))
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                NATIVE_WRITE_NOT_DECLARED,
                "The collection takes no native module writes",
            )
        })
}

/// `422` for each `(pointer, field)` that is not one of `native.fields`.
pub(crate) fn listed<'a>(
    native: &NativeWrite,
    named: impl IntoIterator<Item = (String, &'a str)>,
) -> Result<(), ApiError> {
    for (pointer, field) in named {
        if !native.fields.iter().any(|name| name == field) {
            return Err(ApiError::at(
                StatusCode::UNPROCESSABLE_ENTITY,
                FIELD_NOT_NATIVE,
                format!("'{field}' is not a field the native module writes"),
                &pointer,
            ));
        }
    }
    Ok(())
}

/// The members an upsert names, with their pointers.
fn upsert_fields(upsert: &Upsert) -> Vec<(String, &str)> {
    let mut named = vec![("/match/field".to_owned(), upsert.matching.field.as_str())];
    named.extend(upsert.create.keys().map(|k| (format!("/create/{k}"), k.as_str())));
    if let Some(widen) = &upsert.widen {
        named.push(("/widen/when/field".to_owned(), widen.when.field.as_str()));
        named.extend(widen.set.keys().map(|k| (format!("/widen/set/{k}"), k.as_str())));
    }
    named
}

/// The `ACTIVE` tenant `raw` names (`404` otherwise).
fn active(tenants: &TenantRegistry, raw: &str) -> Result<kn_db::TenantScope, ApiError> {
    TenantId::parse(raw)
        .ok()
        .and_then(|id| tenants.get(id))
        .filter(|tenant| tenant.is_routable())
        .map(|tenant| tenant.scope())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                super::TENANT_NOT_FOUND,
                "The tenant is not active",
            )
        })
}

/// `record` as a lookup answers it: `id` and the listed fields.
fn projected(record: &Record, native: &NativeWrite) -> Value {
    let mut out = Map::new();
    out.insert("id".to_owned(), record.get("id").cloned().unwrap_or(Value::Null));
    for name in &native.fields {
        out.insert(name.clone(), record.get(name).cloned().unwrap_or(Value::Null));
    }
    Value::Object(out)
}

fn plain(body: Value) -> Response {
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST …/lookups`.
pub(crate) async fn lookups(
    State(calls): State<super::InternalCalls>,
    Path((tenant, collection)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let state = &calls.records;
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match lookup(state, &tenant, &collection, &body).await {
        Ok(records) => plain(json!({ "records": records })),
        Err(error) => error.into_response(),
    }
}

async fn lookup(state: &ModuleRecords, tenant: &str, name: &str, body: &[u8]) -> Result<Vec<Value>, ApiError> {
    let (collection, native) = native(&state.pipeline, name)?;
    let request: Match = parse(body)?;
    listed(native, [("/field".to_owned(), request.field.as_str())])?;
    let scope = active(&state.tenants, tenant)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:internal/module_records"))
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let found = store::find_folded(
        &mut Tx::Tenant(&mut tx),
        collection,
        &request.field,
        &request.value,
        MAX_LOOKUP_RECORDS,
    )
    .await?;
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    Ok(found.iter().map(|record| projected(record, native)).collect())
}

/// `POST …/upserts`.
pub(crate) async fn upserts(
    State(calls): State<super::InternalCalls>,
    Path((tenant, collection)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let state = &calls.records;
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match upsert(state, &tenant, &collection, &body).await {
        Ok((id, outcome)) => plain(json!({ "id": id, "outcome": outcome.as_str() })),
        Err(error) => error.into_response(),
    }
}

async fn upsert(state: &ModuleRecords, tenant: &str, name: &str, body: &[u8]) -> Result<(Uuid, Outcome), ApiError> {
    let (collection, native) = native(&state.pipeline, name)?;
    let request: Upsert = parse(body)?;
    listed(native, upsert_fields(&request))?;
    let scope = active(&state.tenants, tenant)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:internal/module_records"))
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let (id, outcome, pending) = write(&state.pipeline, &mut tx, collection, native, &request).await?;
    if outcome == Outcome::Unchanged {
        tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    } else {
        state
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| ApiError::busy(&e))?;
    }
    Ok((id, outcome))
}

/// The upsert in `tx`: the match under a transaction lock on its folded value, so two upserts of
/// one value queue; then the create, the widening or nothing, and the audit entry of a write.
pub(crate) async fn write(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    native: &NativeWrite,
    request: &Upsert,
) -> Result<(Uuid, Outcome, Vec<PendingReceipt>), ApiError> {
    let matching = &request.matching;
    let folded = match &matching.value {
        Value::String(text) => text.to_ascii_lowercase(),
        other => other.to_string(),
    };
    let lock = format!("module-records:{}:{}:{folded}", collection.name(), matching.field);
    store::advisory_lock(&mut Tx::Tenant(tx), &lock).await?;
    let found = store::find_folded(&mut Tx::Tenant(tx), collection, &matching.field, &matching.value, 2).await?;
    let request_ = Request::platform(PlatformWriter::NATIVE_MODULE, None, None);
    let (written, outcome) = match found.as_slice() {
        [] => {
            let written = pipeline
                .create(&mut Tx::Tenant(tx), &request_, collection, request.create.clone())
                .await?;
            (written, Outcome::Created)
        }
        [stored] => {
            let id = record_id(stored)?;
            let widen = request.widen.as_ref().filter(|widen| {
                stored
                    .get(&widen.when.field)
                    .is_some_and(|value| widen.when.values.contains(value))
            });
            let Some(widen) = widen else {
                return Ok((id, Outcome::Unchanged, Vec::new()));
            };
            let written = pipeline
                .update(&mut Tx::Tenant(tx), &request_, collection, id, widen.set.clone())
                .await?;
            (written, Outcome::Widened)
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                AMBIGUOUS_MATCH,
                "The match names more than one record",
            ));
        }
    };
    let id = record_id(&written.record)?;
    let mut pending = written.pending;
    pending.push(audited(pipeline, tx, collection, native, id, outcome).await?);
    Ok((id, outcome, pending))
}

fn record_id(record: &Record) -> Result<Uuid, ApiError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| ApiError::internal(&"a stored record has no id"))
}

/// `module-record.written` details (kn-protocol `event-types.v1.yaml`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Written<'a> {
    provenance: String,
    collection: &'a str,
    record_id: Uuid,
    outcome: &'static str,
}

/// The write's audit entry, in its transaction: the actor is `system` (a platform writer), the
/// module is the collection's `nativeWrite.module`.
async fn audited(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    native: &NativeWrite,
    id: Uuid,
    outcome: Outcome,
) -> Result<PendingReceipt, WriteError> {
    let queue = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| WriteError::Internal("a native module write needs the audit queue".into()))?;
    let details = Written {
        provenance: provenance(native),
        collection: collection.name(),
        record_id: id,
        outcome: outcome.as_str(),
    };
    let built = audit::builder(WRITTEN_EVENT, &NATIVE, None, None)
        .details(&details)
        .build()
        .map_err(audit::refused)?;
    audit::record(queue, &mut Tx::Tenant(tx), built).await
}

/// `module:<id>`.
pub(crate) fn provenance(native: &NativeWrite) -> String {
    format!("module:{}", native.module)
}
