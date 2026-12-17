//! The recording surface of a tenant's own applications and flows (kn-dev spec p10/19 R16-R18):
//! `POST /api/audit-records` writes one audit row of a tenant-defined `custom.*` type as the
//! caller, and `/api/audit-custom-types` manages the tenant's types (the tenant table
//! `audit_custom_type`, resolved by `(tenant, name)`; the static `kn_audit` catalog is never
//! changed at run time). The actor is the caller's, never the body's. **Security path.**

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::records::Operation;
use core_authz::error::document;
use core_authz::{ApiError, AuthzState, RecordGate};
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use kn_audit::Target;
use kn_audit::catalog::is_custom_name;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use uuid::Uuid;

use super::api::{admitted_for, caller, database, invalid, not_found, page_size, parse_body, setting, text, timestamp};

/// `POST`.
pub const RECORDS_PATH: &str = "/{slug}/api/audit-records";
/// `POST` and `GET` (the list).
pub const TYPES_PATH: &str = "/{slug}/api/audit-custom-types";
/// `GET` one and `DELETE`.
pub const TYPE_PATH: &str = "/{slug}/api/audit-custom-types/{id}";

/// R21: the permission of a recording.
pub const WRITE_AUDIT: &str = "WRITE_AUDIT";
/// R18: the permission of a type.
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
/// `409`: a type with rows.
pub const IN_USE: &str = "IN_USE";

const RECORDS: &str = "audit-records";
const TYPES: &str = "audit-custom-types";
const MAX_DETAILS_BYTES: usize = 8 * 1024;

/// The JSON Schema keywords a tenant type's `detailsSchema` may use (R18: a draft 2020-12 subset).
/// `description` and `title` are annotations. No `$ref`, no `x-kn-personal` (R41).
const KEYWORDS: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "maxLength",
    "maximum",
    "minimum",
    "format",
    "description",
    "title",
];

/// Why `schema` is not an allowed `detailsSchema`, or `None` (R18).
pub fn schema_problem(schema: &Value) -> Option<String> {
    fn walk(schema: &Value, root: bool, depth: usize) -> Option<String> {
        if depth > 6 {
            return Some("the schema nests too deeply".to_owned());
        }
        let Some(object) = schema.as_object() else {
            return Some("a schema is an object".to_owned());
        };
        for (key, value) in object {
            if !KEYWORDS.contains(&key.as_str()) {
                return Some(format!("the keyword {key} is not allowed"));
            }
            match (key.as_str(), value) {
                ("type", Value::String(t)) => {
                    if !["object", "string", "integer", "number", "boolean"].contains(&t.as_str()) {
                        return Some(format!("type {t} is not allowed"));
                    }
                }
                ("format", Value::String(f)) => {
                    if !["uuid", "date-time"].contains(&f.as_str()) {
                        return Some(format!("format {f} is not allowed"));
                    }
                }
                ("properties", Value::Object(props)) => {
                    for (name, sub) in props {
                        if name.starts_with("x-kn-") {
                            return Some("no member is marked personal in a tenant type".to_owned());
                        }
                        if let Some(problem) = walk(sub, false, depth + 1) {
                            return Some(problem);
                        }
                    }
                }
                ("additionalProperties", Value::Bool(_)) => {}
                ("additionalProperties", sub) => {
                    if let Some(problem) = walk(sub, false, depth + 1) {
                        return Some(problem);
                    }
                }
                ("required", Value::Array(names)) if names.iter().all(Value::is_string) => {}
                ("enum", Value::Array(values)) if !values.is_empty() && values.len() <= 100 => {}
                ("maxLength", Value::Number(n)) if n.is_u64() => {}
                ("maximum" | "minimum", Value::Number(_)) => {}
                ("description" | "title", Value::String(_)) => {}
                (key, _) => return Some(format!("the value of {key} is not allowed")),
            }
        }
        if root && object.get("type").and_then(Value::as_str) != Some("object") {
            return Some("the schema describes an object".to_owned());
        }
        None
    }
    walk(schema, true, 0)
}

type TypeRow = (Uuid, String, String, String, String, Value, Option<String>, String);

macro_rules! type_columns {
    () => {
        "id, name, category, severity, retention_class, details_schema, description, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
    };
}

fn type_resource(row: TypeRow) -> Value {
    let (id, name, category, severity, class, schema, description, created) = row;
    json!({
        "type": TYPES, "id": id,
        "attributes": {
            "name": name, "category": category, "severity": severity, "retentionClass": class,
            "detailsSchema": schema, "description": description, "createdAt": created,
        },
        "links": {"self": format!("/api/{TYPES}/{id}")},
    })
}

fn one_of(attrs: &Map<String, Value>, name: &str, allowed: &[&str], default: &str) -> Result<String, ApiError> {
    match text(attrs, name, 32)? {
        None => Ok(default.to_owned()),
        Some(v) if allowed.contains(&v.as_str()) => Ok(v),
        Some(_) => Err(invalid(
            format!("{name} is one of {}", allowed.join(", ")),
            &format!("/data/attributes/{name}"),
        )),
    }
}

/// `POST /{slug}/api/audit-custom-types` (R18).
pub(crate) async fn create_type(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let attrs = parse_body(
        &bytes,
        TYPES,
        &[
            "name",
            "category",
            "severity",
            "retentionClass",
            "detailsSchema",
            "description",
        ],
    )?;
    let name = text(&attrs, "name", 120)?.ok_or_else(|| invalid("name is required", "/data/attributes/name"))?;
    if !is_custom_name(&name) {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "reserved",
            "A tenant type is named custom.<segment>, never a platform name",
            "/data/attributes/name",
        ));
    }
    let category = one_of(&attrs, "category", &["custom", "touch"], "custom")?;
    let severity = one_of(&attrs, "severity", &["info", "warning"], "info")?;
    let class = one_of(&attrs, "retentionClass", &["default", "touch"], "default")?;
    let description = text(&attrs, "description", 500)?;
    let schema = attrs
        .get("detailsSchema")
        .cloned()
        .unwrap_or_else(|| json!({"type": "object"}));
    if let Some(problem) = schema_problem(&schema) {
        return Err(invalid(problem, "/data/attributes/detailsSchema"));
    }
    let mut a = admitted_for(&records, &identity, Operation::Create, CUSTOMIZE_APPLICATION).await?;
    let tenant = a.tx.tenant().as_uuid();
    let max = setting(&records, &a.tx, "audit.custom-types.max", 50)
        .await
        .clamp(1, 500);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_custom_type WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(a.tx.conn())
        .await
        .map_err(database)?;
    if u64::try_from(count).unwrap_or(0) >= max {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "AUDIT_CUSTOM_TYPES_LIMIT",
            format!("A tenant has at most {max} custom audit types"),
        ));
    }
    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "INSERT INTO audit_custom_type (id, tenant_id, name, category, severity, retention_class, details_schema, \
         description, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(&category)
    .bind(&severity)
    .bind(&class)
    .bind(&schema)
    .bind(&description)
    .bind(a.user)
    .execute(a.tx.conn())
    .await
    .map_err(database)?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "UNIQUE_VIOLATION",
            "This type already exists",
            "/data/attributes/name",
        ));
    }
    let row: TypeRow = sqlx::query_as(concat!(
        "SELECT ",
        type_columns!(),
        " FROM audit_custom_type WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_one(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.commit().await.map_err(database)?;
    let mut response = document(StatusCode::CREATED, json!({ "data": type_resource(row) }));
    if let Ok(value) = HeaderValue::from_str(&format!("/api/{TYPES}/{id}")) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    Ok(response)
}

/// `GET /{slug}/api/audit-custom-types`.
pub(crate) async fn list_types(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let mut a = admitted_for(&records, &identity, Operation::Read, CUSTOMIZE_APPLICATION).await?;
    let rows: Vec<TypeRow> = sqlx::query_as(concat!(
        "SELECT ",
        type_columns!(),
        " FROM audit_custom_type WHERE tenant_id = $1 ORDER BY name LIMIT $2"
    ))
    .bind(a.tx.tenant().as_uuid())
    .bind(page_size(&query))
    .fetch_all(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.rollback().await.map_err(database)?;
    let data: Vec<Value> = rows.into_iter().map(type_resource).collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/audit-custom-types/{id}`.
pub(crate) async fn one_type(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let mut a = admitted_for(&records, &identity, Operation::Read, CUSTOMIZE_APPLICATION).await?;
    let row: Option<TypeRow> = sqlx::query_as(concat!(
        "SELECT ",
        type_columns!(),
        " FROM audit_custom_type WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(a.tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(a.tx.conn())
    .await
    .map_err(database)?;
    a.tx.rollback().await.map_err(database)?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": type_resource(row.ok_or_else(not_found)?) }),
    ))
}

/// `DELETE /{slug}/api/audit-custom-types/{id}`: refused while rows of the type exist (R18).
pub(crate) async fn delete_type(
    State(records): State<RecordsState<RecordGate>>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let mut a = admitted_for(&records, &identity, Operation::Delete, CUSTOMIZE_APPLICATION).await?;
    let tenant = a.tx.tenant().as_uuid();
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM audit_custom_type WHERE tenant_id = $1 AND id = $2 AND owner_module IS NULL FOR UPDATE")
            .bind(tenant)
            .bind(id)
            .fetch_optional(a.tx.conn())
            .await
            .map_err(database)?;
    let name = name.ok_or_else(not_found)?;
    let used: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM audit_event WHERE tenant_id = $1 AND event_type = $2 LIMIT 1")
            .bind(tenant)
            .bind(&name)
            .fetch_optional(a.tx.conn())
            .await
            .map_err(database)?;
    if used.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            IN_USE,
            "Audit rows of this type exist; the type is kept with them",
        ));
    }
    sqlx::query("DELETE FROM audit_custom_type WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(a.tx.conn())
        .await
        .map_err(database)?;
    a.tx.commit().await.map_err(database)?;
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

/// What a recording asks.
#[derive(Debug)]
pub struct Recording {
    /// The custom type.
    pub event_type: String,
    /// The target, if any.
    pub target: Option<Target>,
    /// The details.
    pub details: Value,
    /// When it happened (default now).
    pub occurred_at: Option<jiff::Timestamp>,
}

/// The target of a recording: `type` a name, `id` and an optional `name`, nothing else.
pub(super) fn target_of(value: &Value) -> Result<Target, ApiError> {
    let pointer = "/data/attributes/target";
    let Some(object) = value.as_object() else {
        return Err(invalid("target is an object", pointer));
    };
    if let Some(extra) = object.keys().find(|k| !["type", "id", "name"].contains(&k.as_str())) {
        return Err(invalid(format!("target has no member {extra}"), pointer));
    }
    let kind = object.get("type").and_then(Value::as_str).unwrap_or_default();
    let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
    let name = match object.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(n)) if n.len() <= 256 => Some(n.clone()),
        _ => return Err(invalid("target.name is a string of at most 256 characters", pointer)),
    };
    let kind_ok = !kind.is_empty()
        && kind.len() <= 32
        && kind.as_bytes()[0].is_ascii_lowercase()
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !kind_ok || id.is_empty() || id.len() > 128 {
        return Err(invalid(
            "target needs a type name and an id of at most 128 characters",
            pointer,
        ));
    }
    Ok(Target::new(kind, id, name))
}

/// Parses the attributes of `POST /api/audit-records` (R17): any member not listed is `400`.
pub fn parse_recording(bytes: &[u8]) -> Result<Recording, ApiError> {
    let attrs = parse_body(bytes, RECORDS, &["eventType", "target", "details", "occurredAt"])?;
    recording_of(&attrs)
}

/// The recording `attrs` name: the route's attributes, or the flow tool `audit.record`'s input.
pub fn recording_of(attrs: &Map<String, Value>) -> Result<Recording, ApiError> {
    if let Some(name) = attrs
        .keys()
        .find(|k| !["eventType", "target", "details", "occurredAt"].contains(&k.as_str()))
    {
        return Err(invalid(
            format!("a recording has no member {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    let event_type =
        text(attrs, "eventType", 120)?.ok_or_else(|| invalid("eventType is required", "/data/attributes/eventType"))?;
    if !is_custom_name(&event_type) {
        return Err(invalid(
            "eventType is a custom.<segment> type of this tenant",
            "/data/attributes/eventType",
        ));
    }
    let target = attrs
        .get("target")
        .filter(|v| !v.is_null())
        .map(target_of)
        .transpose()?;
    let details = attrs.get("details").cloned().unwrap_or_else(|| json!({}));
    if !details.is_object() {
        return Err(invalid("details is an object", "/data/attributes/details"));
    }
    if details.to_string().len() > MAX_DETAILS_BYTES {
        return Err(invalid("details are at most 8 KiB", "/data/attributes/details"));
    }
    Ok(Recording {
        event_type,
        target,
        details,
        occurred_at: timestamp(attrs, "occurredAt")?,
    })
}

/// `details` against a type's schema: `VALIDATION_FAILED` at `/data/attributes/details`.
pub fn validate_details(schema: &Value, details: &Value) -> Result<(), ApiError> {
    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(schema)
        .map_err(|e| database(format!("a stored schema does not build: {e}")))?;
    if let Some(error) = validator.iter_errors(details).next() {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "VALIDATION_FAILED",
            format!("details do not fit the type's schema: {error}"),
            "/data/attributes/details",
        ));
    }
    Ok(())
}

/// `POST /{slug}/api/audit-records` (R17): `201` with the stored row's `id`, `occurredAt` and
/// `eventType`. The row is enqueued in the request's transaction, as the caller.
pub(crate) async fn record(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let recording = parse_recording(&bytes)?;
    let mut a = admitted_for(&records, &identity, Operation::Create, WRITE_AUDIT).await?;
    let tenant = a.tx.tenant().as_uuid();
    let schema: Option<Value> =
        sqlx::query_scalar("SELECT details_schema FROM audit_custom_type WHERE tenant_id = $1 AND name = $2 AND owner_module IS NULL")
            .bind(tenant)
            .bind(&recording.event_type)
            .fetch_optional(a.tx.conn())
            .await
            .map_err(database)?;
    let schema = schema.ok_or_else(|| {
        ApiError::at(
            StatusCode::BAD_REQUEST,
            "UNKNOWN_EVENT_TYPE",
            "This tenant defines no such audit type",
            "/data/attributes/eventType",
        )
    })?;
    validate_details(&schema, &recording.details)?;
    let skew = setting(&records, &a.tx, "audit.record.max-skew-seconds", 300)
        .await
        .min(86_400);
    let now = jiff::Timestamp::now();
    let occurred = match recording.occurred_at {
        Some(at) => {
            let off = (at.as_second() - now.as_second()).unsigned_abs();
            if off > skew {
                return Err(invalid(
                    format!("occurredAt is within {skew} seconds of now"),
                    "/data/attributes/occurredAt",
                ));
            }
            at
        }
        None => now,
    };
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"a recording needs the audit queue"))?;
    let correlation = request_id.to_string();
    let mut builder = core_metadata::audit::builder(&recording.event_type, &a.actor, Some(&correlation), None)
        .at(occurred)
        .details(&recording.details);
    if let Some(target) = recording.target {
        builder = builder.target(Some(target));
    }
    let event = builder
        .build()
        .map_err(|e| invalid(e.to_string(), "/data/attributes"))?;
    let id = event.id();
    let receipt = core_metadata::audit::record(audit, &mut Tx::Tenant(&mut a.tx), event)
        .await
        .map_err(ApiError::from)?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(a.tx, vec![receipt])
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    let mut response = document(
        StatusCode::CREATED,
        json!({"data": {
            "type": RECORDS, "id": id,
            "attributes": {"eventType": recording.event_type, "occurredAt": occurred.to_string()},
        }}),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(attrs: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": RECORDS, "attributes": attrs}})).unwrap()
    }

    /// Kn-dev spec p10/19 R17: a recording names a type, a target and details, and nothing else.
    #[test]
    fn a_recording_has_no_actor_or_tenant_member() {
        let ok = parse_recording(&body(json!({
            "eventType": "custom.invoice-sent",
            "target": {"type": "invoice", "id": "i-1", "name": "INV-1"},
            "details": {"amount": 5},
        })))
        .unwrap();
        assert_eq!(ok.event_type, "custom.invoice-sent");
        for extra in ["actor", "tenantId", "client", "userId", "severity"] {
            let mut attrs = json!({"eventType": "custom.a", "details": {}});
            attrs[extra] = json!("x");
            assert!(parse_recording(&body(attrs)).is_err(), "{extra}");
        }
        assert!(parse_recording(&body(json!({"eventType": "pat.created"}))).is_err());
        assert!(
            parse_recording(&body(
                json!({"eventType": "custom.a", "target": {"type": "x", "id": "1", "tenant": "t"}})
            ))
            .is_err()
        );
        let big = "x".repeat(9000);
        assert!(parse_recording(&body(json!({"eventType": "custom.a", "details": {"a": big}}))).is_err());
    }

    /// Kn-dev spec p10/19 R18: the schema subset.
    #[test]
    fn the_details_schema_is_a_subset() {
        let good = json!({"type": "object", "required": ["id"], "additionalProperties": false,
            "properties": {"id": {"type": "string", "format": "uuid"}, "n": {"type": "integer", "maximum": 5, "minimum": 0},
                "kind": {"enum": ["a", "b"]}}});
        assert_eq!(schema_problem(&good), None);
        assert!(schema_problem(&json!({"type": "object", "$ref": "#/x"})).is_some());
        assert!(
            schema_problem(&json!({"type": "object", "properties": {"a": {"type": "string", "pattern": "x"}}}))
                .is_some()
        );
        assert!(
            schema_problem(&json!({"type": "object", "properties": {"x-kn-personal": {"type": "string"}}})).is_some()
        );
        assert!(schema_problem(&json!({"type": "string"})).is_some());
        let schema =
            json!({"type": "object", "required": ["n"], "properties": {"n": {"type": "integer", "maximum": 5}}});
        assert!(validate_details(&schema, &json!({"n": 3})).is_ok());
        assert!(validate_details(&schema, &json!({"n": 9})).is_err());
        assert!(validate_details(&schema, &json!({})).is_err());
    }
}
