//! The routes of `flow-runs` beyond the generic record routes (kn-dev spec p3/03 C1, C18):
//!
//! - `GET /{slug}/api/flow-runs` lists runs that are not test runs unless the request names
//!   `filter[test]` (C18), so a static route serves it; `POST` on the same path is the generic
//!   create (launch and retry), which the static path would otherwise shadow.
//! - `GET /{slug}/api/flow-runs/{id}/steps` is the run's related link: `flow-run-steps` with
//!   `filter[run]` set to the run, once the run reads (else that read's `404`).
//! - `GET /{slug}/api/flow-runs/{id}/signals` is its other one (spec p3/08 C13): `flow-signals`
//!   with `filter[run]`, the same way.
//!
//! A run's own row, `PATCH` (cancel), `_aggregate` and `_history` stay the generic routes.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_authz::RecordGate;
use core_settings::api::RequestHead;
use kn_service::{RequestId, Routes};

/// The runs' path.
pub const RUNS_PATH: &str = "/{slug}/api/flow-runs";
/// A run's steps.
pub const STEPS_PATH: &str = "/{slug}/api/flow-runs/{id}/steps";
/// A run's signals (spec p3/08 C13).
pub const SIGNALS_PATH: &str = "/{slug}/api/flow-runs/{id}/signals";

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

/// `GET /{slug}/api/flow-runs`: test runs only with `filter[test]` (C18).
async fn list(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path(_): Path<String>,
) -> Response {
    let params = with_param(core_api::records::query_params(&head), "filter[test]", "false", false);
    core_api::records::list_with(State(state), request_id, head, core_flow_runs::FLOW_RUNS, &params).await
}

/// `POST /{slug}/api/flow-runs`: the generic create (a launch or a retry, C1, C13).
async fn create(
    State(state): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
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
