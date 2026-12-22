//! The routes of `flow-runs` beyond the generic record routes (kn-dev spec p3/03 C1, C18):
//!
//! - `GET /{slug}/api/flow-runs` lists runs that are not test runs unless the request names
//!   `filter[test]` (C18), so a static route serves it; `POST` on the same path is the generic
//!   create (launch and retry), which the static path would otherwise shadow.
//! - `GET /{slug}/api/flow-runs/{id}/steps` is the run's related link: `flow-run-steps` with
//!   `filter[run]` set to the run, once the run reads (else that read's `404`).
//! - `GET /{slug}/api/flow-runs/{id}/signals` is its other one (spec p3/08 C13): `flow-signals`
//!   with `filter[run]`, the same way.
//! - The list takes `filter[collection]` and `filter[record]` together, the runs of one record
//!   (kn-dev spec p3/07 C8): either alone is `400 required` at the other.
//! - A launch naming the relationship `record` (spec p3/07 C9): the route reads that record as
//!   the caller, with none of the launch's preconditions, and hands the write the answer in the
//!   record tools' shape (`null` when the read is refused) as the input-only value
//!   `core_flow_runs::hooks::LAUNCH_RECORD`, on this write's state only: `flow-runs` has no record
//!   extension, so no body carries it. The launch hook decides after its own checks (`400
//!   recordNotAllowed`, `400 reference`, `404`). Beside it the route sets
//!   `core_authz::flow_launch::LAUNCH_RECORD_EDITABLE`: whether the caller may update that record
//!   (the decision of an empty `PATCH`, as the caller, delegation included), which a member's
//!   launch of a `recordAccess: edit` flow needs (kn-dev spec p8/19 R11).
//!
//! A run's own row, `PATCH` (cancel), `_aggregate` and `_history` stay the generic routes.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_authz::RecordGate;
use core_authz::flow_launch::LAUNCH_RECORD_EDITABLE;
use core_flow_runs::hooks::LAUNCH_RECORD;
use core_metadata::InputOnly;
use core_settings::api::RequestHead;
use kn_config::Secret;
use kn_service::{RequestId, Routes};
use serde_json::Value;

/// The runs' path.
pub const RUNS_PATH: &str = "/{slug}/api/flow-runs";
/// A run's steps.
pub const STEPS_PATH: &str = "/{slug}/api/flow-runs/{id}/steps";
/// A run's signals (spec p3/08 C13).
pub const SIGNALS_PATH: &str = "/{slug}/api/flow-runs/{id}/signals";

/// The most bytes of a launch's record read the route keeps.
const RECORD_READ_LIMIT: usize = 16 << 20;

/// Adds the routes above.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    RecordsState<RecordGate>: FromRef<S>,
{
    routes
        .get_api(RUNS_PATH, &core_api::routes::LIST, list)
        .post_api(RUNS_PATH, &core_api::routes::NONE, create)
        .get_api(STEPS_PATH, &core_api::routes::LIST, steps)
        .get_api(SIGNALS_PATH, &core_api::routes::LIST, signals)
}

/// `params` with `key=value`: in place of their own `key` when `replace`, else only when they
/// have none. A filter key names its field with or without an operator (`filter[test]` and
/// `filter[test][eq]` both name `test`). The request's URI stays as it was: the edge's assertion
/// signs it.
fn with_param(mut params: Vec<(String, String)>, key: &str, value: &str, replace: bool) -> Vec<(String, String)> {
    let names = |k: &str| k == key || k.strip_prefix(key).is_some_and(|op| op.starts_with('['));
    let named = params.iter().any(|(k, _)| names(k));
    if named && !replace {
        return params;
    }
    params.retain(|(k, _)| !names(k));
    params.push((key.to_owned(), value.to_owned()));
    params
}

/// `GET /{slug}/api/flow-runs`: test runs only with `filter[test]` (C18). The record filters
/// come together (spec p3/07 C8), and a record's reader reads its runs through them (kn-dev spec
/// p3/12 C6): the records route checks both against the request's own parameters, which never
/// hold this default.
async fn list(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path(_): Path<String>,
) -> Response {
    let given = core_api::records::query_params(&head);
    let params = with_param(given, "filter[test]", "false", false);
    core_api::records::list_with(State(state), request_id, head, core_flow_runs::FLOW_RUNS, &params).await
}

/// The `{type, id}` a launch's body names as its `record` (spec p3/07 C9); `None` for a retry,
/// whose hook refuses it, and for a body the body parser answers.
fn named_record(bytes: &[u8]) -> Option<(String, String)> {
    let body: Value = serde_json::from_slice(bytes).ok()?;
    let relationships = body.pointer("/data/relationships")?;
    if relationships
        .pointer("/retryOf/data")
        .is_some_and(|data| !data.is_null())
    {
        return None;
    }
    let data = relationships.pointer("/record/data")?;
    Some((
        data.get("type")?.as_str()?.to_owned(),
        data.get("id")?.as_str()?.to_owned(),
    ))
}

/// Whether the identity may update record `id` of `collection` (kn-dev spec p8/19 R11): the
/// decision an empty `PATCH` of it would get, for a member launch's `recordAccess: edit`. A
/// refusal of the decision itself is `false`; only a failure to decide is an error.
pub(crate) async fn record_editable(
    state: &RecordsState<RecordGate>,
    identity: &<RecordGate as core_api::records::Gate>::Identity,
    collection: &str,
    id: &str,
) -> Result<bool, core_api::error::ApiError> {
    match crate::record_tools::identity_record_access(
        state,
        identity,
        collection,
        std::slice::from_ref(&id.to_owned()),
        crate::record_tools::RecordAccess::Update,
    )
    .await
    {
        Ok(answers) => Ok(answers.first().copied().unwrap_or(false)),
        Err(error) if error.status().is_client_error() => Ok(false),
        Err(error) => Err(error),
    }
}

/// The input-only values of a launch about one record (spec p3/07 C9, kn-dev spec p8/19 R11): the
/// record as a tool reads it (`null` when the read was refused) and, when it was read, whether
/// the caller may update it. The one place a launch's record is shaped, for the route and for a
/// bulk job's flow row (kn-dev spec p8/26 R19).
pub(crate) fn launch_values(record: Value, id: &str, editable: Option<bool>) -> InputOnly {
    let mut values = BTreeMap::new();
    if let Some(editable) = editable.filter(|_| !record.is_null()) {
        values.insert(
            LAUNCH_RECORD_EDITABLE.to_owned(),
            Secret::new(serde_json::json!({"id": id, "editable": editable})),
        );
    }
    values.insert(LAUNCH_RECORD.to_owned(), Secret::new(record));
    InputOnly::new(core_flow_runs::FLOW_RUNS, values)
}

/// The record a launch names, read as the caller (spec p3/07 C9): the input-only values of its
/// write, or the read's own answer when it could not be made (`503`, `500`). A refused read
/// (`404`, `403`, `400`) is `null`: the hook answers `404` once the launch's checks pass.
async fn launch_record(
    state: &RecordsState<RecordGate>,
    request_id: &RequestId,
    head: &RequestHead,
    bytes: &[u8],
) -> Result<Option<InputOnly>, Box<Response>> {
    let Some((collection, id)) = named_record(bytes) else {
        return Ok(None);
    };
    let mut read = head.clone();
    for precondition in [
        header::IF_MATCH,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::IF_UNMODIFIED_SINCE,
    ] {
        read.headers.remove(precondition);
    }
    let answer = core_api::records::get_with(
        State(state.clone()),
        request_id.clone(),
        read,
        &collection,
        id.clone(),
        &[],
    )
    .await;
    let record = match answer.status() {
        StatusCode::OK => {
            let body = axum::body::to_bytes(answer.into_body(), RECORD_READ_LIMIT)
                .await
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            body.as_ref()
                .and_then(|document| document.get("data"))
                .map_or(Value::Null, core_api::records::tool_resource)
        }
        status if status.is_client_error() => Value::Null,
        _ => return Err(Box::new(answer)),
    };
    let editable = if record.is_null() {
        None
    } else {
        use core_api::records::Gate as _;
        match state.gate().identify(head).await {
            Ok(identity) => match record_editable(state, &identity, &collection, &id).await {
                Ok(editable) => Some(editable),
                Err(error) => {
                    let ctx = core_api::records::context(request_id.clone(), head, state.settings());
                    return Err(Box::new(ctx.error(error)));
                }
            },
            Err(_) => Some(false),
        }
    };
    Ok(Some(launch_values(record, &id, editable)))
}

/// `POST /{slug}/api/flow-runs`: the generic create (a launch or a retry, C1, C13), with a
/// launch's record read first (spec p3/07 C9).
async fn create(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let state = match launch_record(&state, &request_id, &head, &bytes).await {
        Ok(Some(input)) => state.with_input_only(Arc::new(input)),
        Ok(None) => state,
        Err(answer) => return *answer,
    };
    core_api::records::create(
        State(state),
        request_id,
        head,
        Path((slug, core_flow_runs::FLOW_RUNS.to_owned())),
        bytes,
    )
    .await
}

/// `GET /{slug}/api/flow-runs/{id}/steps`: the run's steps, once the run reads (C1, C15).
async fn steps(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    related(state, request_id, head, id, core_flow_runs::FLOW_RUN_STEPS).await
}

/// `GET /{slug}/api/flow-runs/{id}/signals`: the run's signals, once the run reads (spec p3/08
/// C13).
async fn signals(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    related(state, request_id, head, id, core_flow_runs::FLOW_SIGNALS).await
}

/// The rows of `collection` whose `run` is the run `id`, once the run reads.
async fn related(
    state: RecordsState<RecordGate>,
    request_id: RequestId,
    head: RequestHead,
    id: String,
    collection: &str,
) -> Response {
    // The run, read as the caller with none of the list's parameters or preconditions.
    let mut run = head.clone();
    run.headers.remove(header::IF_NONE_MATCH);
    run.headers.remove(header::IF_MODIFIED_SINCE);
    let read = core_api::records::get_with(
        State(state.clone()),
        request_id.clone(),
        run,
        core_flow_runs::FLOW_RUNS,
        id.clone(),
        &[],
    )
    .await;
    if read.status() != StatusCode::OK {
        return read;
    }
    let params = with_param(core_api::records::query_params(&head), "filter[run]", &id, true);
    core_api::records::list_with(State(state), request_id, head, collection, &params).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn the_run_list_hides_test_runs_unless_asked() {
        let listed = with_param(pairs(&[("sort", "-queuedAt")]), "filter[test]", "false", false);
        assert_eq!(listed, pairs(&[("sort", "-queuedAt"), ("filter[test]", "false")]));
        let asked = with_param(pairs(&[("filter[test]", "true")]), "filter[test]", "false", false);
        assert_eq!(asked, pairs(&[("filter[test]", "true")]));
        let with_op = with_param(pairs(&[("filter[test][eq]", "true")]), "filter[test]", "false", false);
        assert_eq!(with_op, pairs(&[("filter[test][eq]", "true")]));
        let other = with_param(pairs(&[("filter[tests]", "x")]), "filter[test]", "false", false);
        assert_eq!(other, pairs(&[("filter[tests]", "x"), ("filter[test]", "false")]));
    }

    /// Spec p3/07 C9: a launch's record is read; a retry's is the hook's to refuse.
    #[test]
    fn a_launch_names_its_record() {
        let launch = br#"{"data":{"type":"flow-runs","relationships":{"flow":{"data":{"type":"flows","id":"f"}},"record":{"data":{"type":"invoices","id":"r"}}}}}"#;
        assert_eq!(named_record(launch), Some(("invoices".to_owned(), "r".to_owned())));
        let retry = br#"{"data":{"type":"flow-runs","relationships":{"retryOf":{"data":{"type":"flow-runs","id":"x"}},"record":{"data":{"type":"invoices","id":"r"}}}}}"#;
        assert_eq!(named_record(retry), None);
        assert_eq!(named_record(br#"{"data":{"type":"flow-runs"}}"#), None);
        assert_eq!(named_record(b"not json"), None);
    }

    #[test]
    fn the_steps_link_filters_on_its_run_alone() {
        let steps = with_param(
            pairs(&[
                ("filter[run]", "other"),
                ("filter[run][ne]", "r1"),
                ("sort", "sequence"),
            ]),
            "filter[run]",
            "r1",
            true,
        );
        assert_eq!(steps, pairs(&[("sort", "sequence"), ("filter[run]", "r1")]));
    }
}
