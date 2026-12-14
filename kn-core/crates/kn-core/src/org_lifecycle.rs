//! Node lifecycle (kn-dev spec p9/12): the routes the generic record routes do not serve.
//!
//! The export's files and its early erasure live below an offboarding
//! (`/{slug}/api/org-node-offboardings/{id}/export/…`), where no generic route reaches. Until the
//! export lands they are registered here and answer `404 NOT_FOUND`, as a missing export does
//! (R35, R37), so the tree table and core's routes agree (spec p9/04 R16) and nothing is served.

use axum::extract::State;
use axum::response::Response;
use core_api::records::RecordsState;
use core_authz::records::RecordGate;
use core_settings::api::RequestHead;
use kn_service::{RequestId, Routes};

/// The offboardings' collection, whose export routes these are.
pub const OFFBOARDINGS: &str = "org-node-offboardings";

/// `GET`: the export's manifest (R35).
pub const MANIFEST_PATH: &str = "/{slug}/api/org-node-offboardings/{id}/export/manifest";
/// `GET`: one export part (R35).
pub const PART_PATH: &str = "/{slug}/api/org-node-offboardings/{id}/export/parts/{n}";
/// `DELETE`: the requester's early erasure of a purged node's export (R37).
pub const EXPORT_PATH: &str = "/{slug}/api/org-node-offboardings/{id}/export";

/// Adds the export routes. The manifest and the parts are files, not JSON:API documents (rule 2).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    RecordsState<RecordGate>: axum::extract::FromRef<S>,
{
    routes
        .get(MANIFEST_PATH, not_yet)
        .get(PART_PATH, not_yet)
        .delete(EXPORT_PATH, not_yet)
}

/// `404 NOT_FOUND`: no export is served yet.
async fn not_yet(state: State<RecordsState<RecordGate>>, request_id: RequestId, head: RequestHead) -> Response {
    core_api::routes::not_found(state.settings().clone(), request_id, head).await
}
