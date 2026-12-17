//! Node lifecycle (kn-dev spec p9/12): the routes the generic record routes do not serve.
//!
//! - [`provision`]: `POST /{slug}/api/org-node-provisions` (R7–R15).
//! - [`offboardings`]: an offboarding's start and cancel (R22–R28).
//!
//! - [`export`]: the export job (R30–R34), [`blockers`] (R39), [`download`]: the export's files and
//!   its early erasure below an offboarding (`/{slug}/api/org-node-offboardings/{id}/export/…`,
//!   R35, R37, R58), [`erase`]: the erasure, the ledger's `records.erased` and the expiry job
//!   (R37, R54).
//! - [`purge`]: the purge job (R40–R51) the confirm and a resume enqueue.

use core_api::records::RecordsState;
use core_authz::records::RecordGate;
use kn_service::Routes;

pub mod blockers;
pub mod download;
pub mod end_work;
pub mod erase;
pub mod export;
pub mod offboardings;
pub mod provision;
pub mod purge;
pub mod tools;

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
    core_authz::AuthzState: axum::extract::FromRef<S>,
{
    routes
        // R7: a command with no read route; the node is read at `/api/org-nodes/{id}` (R14).
        .post_api(provision::PATH, &provision::POLICY, provision::provision)
        // R23, R28: the start and the cancel; the reads are the generic routes' (R29).
        .post_api(offboardings::PATH, &core_api::routes::NONE, offboardings::start)
        .get_api(offboardings::PATH, &core_api::routes::LIST, offboardings::list)
        .patch_api(offboardings::ONE_PATH, &core_api::routes::NONE, offboardings::update)
        .get_api(offboardings::ONE_PATH, &core_api::routes::GET, offboardings::one)
        // R35, R37: files, not JSON:API documents (rule 2), and the early erasure.
        .get(MANIFEST_PATH, download::manifest)
        .get(PART_PATH, download::part)
        .delete(EXPORT_PATH, download::delete)
}

/// Accepts wire IDs from the record API while preserving UUIDs from existing command clients.
fn stored_id(prefixes: &core_model::Prefixes, collection: &str, id: &str) -> Option<uuid::Uuid> {
    prefixes
        .stored(collection, id)
        .ok()
        .or_else(|| uuid::Uuid::try_parse(id).ok())
}
