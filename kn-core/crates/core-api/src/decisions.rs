//! `POST /{slug}/api/decision-table-evaluations` (kn-dev spec p10/05 R31): a dry run of a decision
//! table, answered as a creation resource that is not stored (`201`, no `Location`,
//! `Cache-Control: no-store`).
//!
//! The caller needs `read` on `decision-tables` (`VIEW_SETUP`, R17, R29). The evaluation reads no
//! record: the table is read, compiled and evaluated on the inputs in the request's own
//! transaction, which is rolled back. An unknown or inactive table is `404`; a wrong input is
//! `422 DECISION_INPUT_INVALID` naming the input and never its value; the other evaluation
//! errors answer `201` with `attributes.error` so a tester sees why.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_catalogs::money::CurrencyTable;
use core_decisions::EvalError;
use core_query::Fresh;
use core_settings::api::RequestHead;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{ApiError, Context, VALIDATION_TITLE};
use crate::records::{Gate, Operation as RecordOperation, RecordsState, context, db_error};

/// The resource type.
const TYPE: &str = "decision-table-evaluations";

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail.to_owned())
        .with_source(Source::Pointer(pointer.to_owned()))
}

fn parse(bytes: &[u8]) -> Result<Map<String, Value>, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data", "The body is not JSON"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data", "The document has no data object"))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(malformed(
            "/data/type",
            "The resource type is decision-table-evaluations",
        ));
    }
    if data.get("relationships").is_some() {
        return Err(malformed(
            "/data/relationships",
            "A decision-table evaluation has no relationships",
        ));
    }
    data.get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| malformed("/data/attributes", "The resource has no attributes"))
}

/// The handler.
pub async fn evaluate<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let mut response = match serve(&state, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn serve<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let identity = state.gate.identify(head).await?;
    if state.gate.is_guest(&identity) || state.gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let attributes = parse(bytes)?;
    if let Some(unknown) = attributes.keys().find(|k| !["table", "inputs"].contains(&k.as_str())) {
        return Err(malformed(&format!("/data/attributes/{unknown}"), "Unknown attribute"));
    }
    let Some(name) = attributes.get("table").and_then(Value::as_str) else {
        return Err(malformed("/data/attributes/table", "table is a decision table's name"));
    };
    let Some(inputs) = attributes.get("inputs").and_then(Value::as_object) else {
        return Err(malformed("/data/attributes/inputs", "inputs is an object"));
    };
    let scope = state.gate.scope(&identity);
    let mut tx = state
        .db
        .begin_tenant_read(&scope, state.gate.binding(&identity))
        .await
        .map_err(db_error)?;
    let caller = state.gate.caller(&identity, &mut tx).await?;
    let tables = state
        .engine
        .resolve(&mut tx, core_metadata::decisions::DECISION_TABLES, Fresh::Registry)
        .await?
        .collection;
    state
        .gate
        .access(&caller, &mut tx, &tables, RecordOperation::Read)
        .await?;
    let view = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let limits = core_metadata::decisions::limits_of(&view);
    let loaded = core_metadata::decisions::load(&mut tx, name, &limits, CurrencyTable::current())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.rollback().await.map_err(db_error)?;
    let Some(loaded) = loaded else {
        return Err(ApiError::of(
            ErrorObject::new(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "The decision table does not exist".to_owned(),
            )
            .with_source(Source::Pointer("/data/attributes/table".to_owned())),
        ));
    };
    let meta = json!({"table": name, "version": loaded.version});
    let mut attributes = Map::new();
    attributes.insert("table".to_owned(), json!(name));
    attributes.insert("inputs".to_owned(), Value::Object(inputs.clone()));
    match loaded.table.evaluate(inputs) {
        Ok(outcome) => {
            let mut result = outcome.to_json();
            result["meta"] = meta.clone();
            attributes.insert("result".to_owned(), result);
        }
        Err(EvalError::InputInvalid { input }) => {
            return Err(ApiError::of(
                ErrorObject::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "DECISION_INPUT_INVALID",
                    format!("The input '{input}' is not valid for the table"),
                )
                .with_title(VALIDATION_TITLE)
                .with_source(Source::Pointer(format!("/data/attributes/inputs/{input}")))
                .with_meta("input", json!(input)),
            ));
        }
        Err(error) => {
            let mut object = Map::new();
            object.insert("code".to_owned(), json!(error.code()));
            if let EvalError::Ambiguous { rows } = &error {
                object.insert("rows".to_owned(), json!(rows));
            }
            attributes.insert("error".to_owned(), Value::Object(object));
        }
    }
    let body = json!({
        "data": {
            "type": TYPE,
            "id": Uuid::now_v7().to_string(),
            "attributes": attributes,
            "meta": meta,
        }
    });
    Ok(ctx.document(StatusCode::CREATED, &body))
}
