//! Data snapshots (kn-dev spec p10/07, **security path**): immutable, digested copies of what a
//! spec pins (settings, config items, records), captured as the caller, read back only by a viewer
//! who may still read all of it.
//!
//! - [`capture`]: `POST /{slug}/api/data-snapshots` and the shared capture (R8-R13).
//! - [`read`]: the list, one snapshot, its items, `_verify`, `_diff`, `PATCH` and `DELETE` (R14-R19).
//! - [`retention`]: the job type `core.snapshots.retention` (R20, R21).
//! - [`store`]: the only Rust that names `snapshot_spec`, `data_snapshot` and `data_snapshot_item`.

pub(crate) mod capture;
pub(crate) mod read;
pub mod retention;
pub(crate) mod store;

use std::time::Duration;

use axum::extract::FromRef;
use axum::http::StatusCode;
use core_api::RecordsState;
use core_api::error::ApiError;
use core_authz::RecordGate;
use core_outbox::Emitter;
use kn_jsonapi::Policy;
use kn_service::Routes;
use kn_settings::View;
use serde_json::{Map, Value, json};

/// The snapshots' type.
pub const DATA_SNAPSHOTS: &str = "data-snapshots";
/// The capture and list path.
pub const PATH: &str = "/{slug}/api/data-snapshots";
/// One snapshot.
pub const ONE_PATH: &str = "/{slug}/api/data-snapshots/{id}";
/// Its items.
pub const ITEMS_PATH: &str = "/{slug}/api/data-snapshots/{id}/items";
/// `_verify`.
pub const VERIFY_PATH: &str = "/{slug}/api/data-snapshots/{id}/_verify";
/// `_diff`.
pub const DIFF_PATH: &str = "/{slug}/api/data-snapshots/{id}/_diff";
/// The permission that sees every snapshot's row and deletes after the minimum age (C7).
pub const MANAGE_SNAPSHOTS: &str = "MANAGE_SNAPSHOTS";

/// The error codes (`docs/errors.md` → Data snapshots).
pub mod codes {
    /// `422`: a named record or a setting is not readable by the capturer (R10).
    pub const ITEM_HIDDEN: &str = "SNAPSHOT_ITEM_HIDDEN";
    /// `422`: a size limit (R11).
    pub const TOO_LARGE: &str = "SNAPSHOT_TOO_LARGE";
    /// `422`: the tenant's byte budget (R29).
    pub const STORAGE_FULL: &str = "SNAPSHOT_STORAGE_FULL";
    /// `403`: the viewer may not read everything the snapshot holds (R17).
    pub const CONTENT_WITHHELD: &str = "SNAPSHOT_CONTENT_WITHHELD";
}

/// The audit events (R18, R20, R24).
pub(crate) mod events {
    pub(crate) const CAPTURED: &str = "data-snapshot.captured";
    pub(crate) const DELETED: &str = "data-snapshot.deleted";
    pub(crate) const VERIFY_FAILED: &str = "data-snapshot.verify-failed";
}

/// The `snapshots.*` settings a request reads (R11, R14, R29), each clamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SnapshotSettings {
    pub(crate) max_items: u64,
    pub(crate) max_bytes: u64,
    pub(crate) max_records_per_selector: u64,
    pub(crate) max_selectors: u64,
    pub(crate) deadline: Duration,
    pub(crate) max_retain_days: u64,
    pub(crate) default_retain_days: u64,
    pub(crate) min_age_days: u64,
    pub(crate) max_tenant_bytes: u64,
    pub(crate) request_timeout: Duration,
}

impl SnapshotSettings {
    /// The values of `view`.
    pub(crate) fn of_view(view: &View) -> Self {
        let get = |key: &str, default: u64, min: u64, max: u64| view.u64_or(key, default).clamp(min, max);
        let shutdown = get("service.shutdown.deadline-ms", 30_000, 1000, 300_000);
        Self {
            max_items: get("snapshots.max-items", 500, 1, 5000),
            max_bytes: get("snapshots.max-bytes", 1_048_576, 1024, 33_554_432),
            max_records_per_selector: get("snapshots.max-records-per-selector", 200, 1, 1000),
            max_selectors: get("snapshots.max-selectors", 50, 1, 500),
            deadline: Duration::from_millis(
                get("snapshots.capture-deadline-ms", 10_000, 1000, 28_000).min(shutdown.saturating_sub(2000).max(1000)),
            ),
            max_retain_days: get("snapshots.max-retain-days", 0, 0, 36_500),
            default_retain_days: get("snapshots.default-retain-days", 0, 0, 36_500),
            min_age_days: get("snapshots.min-age-before-delete-days", 1, 0, 365),
            max_tenant_bytes: get("snapshots.max-bytes-per-tenant", 1_073_741_824, 1, 1_099_511_627_776),
            request_timeout: Duration::from_secs(get("api.request-timeout-seconds", 25, 1, 29)),
        }
    }
}

/// The routes' state.
#[derive(Clone)]
pub struct Snapshots {
    pub(crate) records: RecordsState<RecordGate>,
    pub(crate) emitter: Emitter,
}

impl Snapshots {
    /// The state over the record routes' own and the outbox.
    pub fn new(records: RecordsState<RecordGate>, emitter: Emitter) -> Self {
        Self { records, emitter }
    }
}

/// `GET /data-snapshots`: the filters and cursor pages (newest first is a stable key).
pub(crate) const LIST: Policy = Policy::new().filter().cursor();
/// `GET …/items`: filters and cursor pages.
pub(crate) const ITEMS: Policy = Policy::new().filter().cursor();
/// `_diff`: the other snapshot (R19).
pub(crate) const DIFF: Policy = Policy::new().params(&["withSnapshot"]);

/// Adds the routes (→ Routes).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Snapshots: FromRef<S>,
{
    routes
        .post_api(PATH, &core_api::routes::NONE, capture::capture)
        .get_api(PATH, &LIST, read::list)
        .get_api(ONE_PATH, &core_api::routes::NONE, read::get)
        .patch_api(ONE_PATH, &core_api::routes::NONE, read::patch)
        .delete_api(ONE_PATH, &core_api::routes::NONE, read::delete)
        .get_api(ITEMS_PATH, &ITEMS, read::items)
        .get_api(VERIFY_PATH, &core_api::routes::NONE, read::verify_route)
        .get_api(DIFF_PATH, &DIFF, read::diff_route)
}

/// `404 NOT_FOUND`: a snapshot that does not exist or that the caller may not see (R16).
pub(crate) fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such snapshot")
}

/// A `422` with `code`, `meta`.
pub(crate) fn unprocessable(code: &str, detail: &str, m: Map<String, Value>) -> ApiError {
    let error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail);
    if m.is_empty() { error } else { error.with_meta(m) }
}

/// A `meta` map.
pub(crate) fn meta(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

/// A `400` at a pointer of the body.
pub(crate) fn invalid(member: &str, code: &str, detail: &str) -> ApiError {
    ApiError::from(core_metadata::WriteError::Validation(vec![
        core_metadata::FieldError::new(member, code, detail),
    ]))
}

/// Marks an answer `no-store`.
pub(crate) fn no_store(mut response: axum::response::Response) -> axum::response::Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// Takes the value out of every item that holds `(collection, record)`, keeping its key and
/// digest (R27). The erasure policy that calls it is spec p10/08's. Returns the items redacted.
///
/// # Errors
/// A database error.
pub async fn redact(tx: &mut kn_db::TenantTx<'_>, collection: &str, record: uuid::Uuid) -> Result<u64, sqlx::Error> {
    store::redact(tx, collection, record).await
}

/// Decode a subject in the current tenant and verify its wire prefix against its collection.
async fn subject_id(
    state: &Snapshots,
    tx: &mut kn_db::TenantTx<'_>,
    collection: &str,
    text: &str,
) -> Result<Option<uuid::Uuid>, ApiError> {
    match state
        .records
        .engine()
        .resolve(tx, collection, core_query::Fresh::Registry)
        .await
    {
        Ok(resolved) => Ok(resolved.collection.prefixes.stored_or_bare(collection, text).ok()),
        Err(core_query::EngineError::CollectionNotFound(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// `snap` as a `data-snapshots` resource (R15).
pub(crate) fn resource(slug: &str, snap: &store::Snap) -> Value {
    let at = |micros: i64| {
        jiff::Timestamp::from_microsecond(micros)
            .map(|t| t.to_string())
            .unwrap_or_default()
    };
    let mut relationships = Map::new();
    if let Some(user) = snap.captured_by {
        relationships.insert(
            "capturedBy".to_owned(),
            json!({"data": {"type": "users", "id": user.to_string()}}),
        );
    }
    if let Some((collection, id)) = &snap.subject {
        relationships.insert(
            "subject".to_owned(),
            json!({"data": {"type": collection, "id": id.to_string()}}),
        );
    }
    json!({
        "type": DATA_SNAPSHOTS,
        "id": snap.id.to_string(),
        "attributes": {
            "spec": snap.spec,
            "specVersion": snap.spec_version,
            "label": snap.label,
            "parameters": snap.parameters,
            "algorithm": snap.algorithm,
            "digest": snap.digest,
            "itemCount": snap.item_count,
            "bytes": snap.byte_size,
            "capturedAt": at(snap.captured_micros),
            "retainUntil": snap.retain_micros.map(at),
        },
        "relationships": relationships,
        "links": {"self": format!("/{slug}/api/data-snapshots/{}", snap.id)},
    })
}
