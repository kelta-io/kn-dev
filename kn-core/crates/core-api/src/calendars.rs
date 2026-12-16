//! `POST /{slug}/api/calendar-evaluations` (kn-dev spec p10/20 R18): one evaluation of the
//! calendar operations of R10, answered as a creation resource that is not stored (`201`, no
//! `Location`, `Cache-Control: no-store`).
//!
//! The caller needs `read` on `calendars`. The rows are read in the request's own transaction at
//! the caller's node binding and kept only for the request (R16). A calendar the body does not
//! name is `calendar.default` resolved at the caller's node (R2).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_calendars::evaluate::{self, Operation};
use core_calendars::pg::PgStore;
use core_calendars::{CalendarError, Evaluator, Limits};
use core_query::Fresh;
use core_settings::api::RequestHead;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{ApiError, Context, VALIDATION_TITLE};
use crate::records::{Gate, Operation as RecordOperation, RecordsState, context, db_error};

/// The resource type.
const TYPE: &str = "calendar-evaluations";
/// The setting of R2.
const DEFAULT: &str = "calendar.default";

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail.to_owned())
        .with_source(Source::Pointer(pointer.to_owned()))
}

fn at(field: &str) -> Source {
    Source::Pointer(format!("/data/attributes/{field}"))
}

fn invalid(code: &str, field: &str, detail: String) -> ApiError {
    ApiError::of(
        ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
            .with_title(VALIDATION_TITLE)
            .with_source(at(field)),
    )
}

/// What an evaluation's refusal answers (R11, R17, R18).
pub fn refusal(error: CalendarError) -> ApiError {
    match error {
        CalendarError::Argument { field, code, message } => invalid(code, field, message),
        CalendarError::UnknownCalendar(_) => invalid("reference", "calendar", error.to_string()),
        CalendarError::UnknownSchedule(_) => invalid("reference", "schedule", error.to_string()),
        CalendarError::UnknownRule(_) => invalid("reference", "rule", error.to_string()),
        CalendarError::NotSpecified => invalid("calendarNotSpecified", "calendar", error.to_string()),
        CalendarError::RangeTooLarge { limit } => ApiError::of(
            ErrorObject::new(StatusCode::BAD_REQUEST, "calendarRangeTooLarge", error.to_string())
                .with_title(VALIDATION_TITLE)
                .with_meta("limit", json!(limit)),
        ),
        CalendarError::NotDefined { ref calendar, date } => ApiError::of(
            ErrorObject::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CALENDAR_NOT_DEFINED",
                error.to_string(),
            )
            .with_meta("calendar", json!(calendar))
            .with_meta("date", json!(date.to_string())),
        ),
        CalendarError::NoWorkingDay { ref calendar, from, .. } => ApiError::of(
            ErrorObject::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CALENDAR_NO_WORKING_DAY",
                error.to_string(),
            )
            .with_meta("calendar", json!(calendar))
            .with_meta("date", json!(from.to_string())),
        ),
        CalendarError::Store(ref cause) => ApiError::internal(cause),
    }
}

fn parse(bytes: &[u8]) -> Result<Map<String, Value>, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data", "The body is not JSON"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data", "The document has no data object"))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(malformed("/data/type", "The resource type is calendar-evaluations"));
    }
    if data.get("relationships").is_some() {
        return Err(malformed(
            "/data/relationships",
            "A calendar evaluation has no relationships",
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
    let mut attributes = parse(bytes)?;
    let operation = match attributes.remove("operation") {
        Some(Value::String(name)) => Operation::parse(&name)
            .ok_or_else(|| invalid("enum", "operation", format!("{name} is not an operation")))?,
        Some(_) => return Err(invalid("type", "operation", "operation is a string".into())),
        None => return Err(invalid("required", "operation", "operation is required".into())),
    };
    if let Some(unknown) = attributes
        .keys()
        .find(|k| !evaluate::ALL_ATTRIBUTES.contains(&k.as_str()))
    {
        return Err(malformed(&format!("/data/attributes/{unknown}"), "Unknown attribute"));
    }
    let scope = state.gate.scope(&identity);
    let mut tx = state
        .db
        .begin_tenant_read(&scope, state.gate.binding(&identity))
        .await
        .map_err(db_error)?;
    let caller = state.gate.caller(&identity, &mut tx).await?;
    let calendars = state
        .engine
        .resolve(&mut tx, "calendars", Fresh::Registry)
        .await?
        .collection;
    state
        .gate
        .access(&caller, &mut tx, &calendars, RecordOperation::Read)
        .await?;
    let view = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let limits = Limits::of(&state.settings, scope.id()).await;
    // R2: `calendar.default` at the caller's node (the nearest node's value wins).
    let node = tx.node();
    let path = core_settings::nodes::path_in(&mut tx, node)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .unwrap_or_default();
    let default: Option<String> = view.with_nodes(path).get_or(DEFAULT, None);
    let now = jiff::Timestamp::now();
    let mut evaluator = Evaluator::new(PgStore::new(&mut tx), limits);
    let answer = evaluate::run(&mut evaluator, operation, &attributes, default.as_deref(), now)
        .await
        .map_err(refusal)?;
    drop(evaluator);
    tx.rollback().await.map_err(db_error)?;
    let mut meta = answer.meta;
    meta.insert("chain".to_owned(), json!(answer.chain));
    let body = json!({
        "data": {
            "type": TYPE,
            "id": Uuid::now_v7().to_string(),
            "attributes": {"operation": operation.name(), "result": answer.result},
            "meta": meta,
        }
    });
    Ok(ctx.document(StatusCode::CREATED, &body))
}
