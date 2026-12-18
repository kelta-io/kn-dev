//! Defined values' routes (kn-dev spec p10/11, **security path**): the publish action (R6) and
//! the resolution route (R35), and the re-validation job (R39, R40).
//!
//! - [`publish`]: `POST /{slug}/api/field-definition-sets/{id}/_publish`, a thin caller of the
//!   pipeline's write of `status: published` (the checks, the version and the stamp are the set
//!   hooks', `core_metadata::defined_sets`).
//! - [`revalidate`]: `POST /{slug}/api/defined-value-revalidations` (R39).
//! - [`resolve`]: `GET /{slug}/api/{collection}/_defined-fields/{field}`, the set a new record
//!   takes, with the items the caller may read.

pub(crate) mod resolve;
pub(crate) mod revalidate;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::Response;
use core_api::{Gate, RecordsState};
use core_authz::RecordGate;
use core_settings::api::RequestHead;
use kn_service::{RequestId, Routes};
use serde_json::json;

/// The publish action's path (R6).
pub const PUBLISH_PATH: &str = "/{slug}/api/field-definition-sets/{id}/_publish";
/// The resolution route's path (R35).
pub const RESOLVE_PATH: &str = "/{slug}/api/{collection}/_defined-fields/{field}";

/// The re-validation run's path (R39).
pub const REVALIDATE_PATH: &str = "/{slug}/api/defined-value-revalidations";

/// The resolution route's query parameters (R35): one `select[<key>]` per selector key, the date
/// and the node.
pub(crate) const RESOLVE: kn_jsonapi::Policy = kn_jsonapi::Policy::new().select().params(&["asOf", "orgNode"]);

/// Adds the routes.
pub fn add<S, G>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    RecordsState<G>: axum::extract::FromRef<S>,
{
    routes
        .post_api(PUBLISH_PATH, &core_api::routes::NONE, publish::<G>)
        .get_api(RESOLVE_PATH, &RESOLVE, resolve::resolve::<G>)
}

pub(crate) fn add_jobs<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    RecordsState<RecordGate>: axum::extract::FromRef<S>,
{
    routes
        .post_api(REVALIDATE_PATH, &core_api::routes::NONE, revalidate::create)
        .get_api(
            "/{slug}/api/defined-value-revalidations/{id}",
            &core_api::routes::NONE,
            revalidate::show,
        )
}

/// `POST …/{id}/_publish` (R6): the write `status: published` of the set, as the caller, through
/// the record route's own steps: its permission, its checks (`409 definedSetEmpty`, `RANGE_OVERLAP`,
/// …), its version and stamp, its record event and audit event.
pub(crate) async fn publish<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let body = json!({"data": {
        "type": core_metadata::defined_sets::SETS,
        "id": id,
        "attributes": {"status": "published"},
    }});
    core_api::records::update::<G>(
        State(state),
        request_id,
        head,
        Path((slug, core_metadata::defined_sets::SETS.to_owned(), id)),
        Bytes::from(body.to_string()),
    )
    .await
}
