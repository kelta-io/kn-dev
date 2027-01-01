//! Documents (kn-dev spec p6/12, **security path**): PDFs of records, generated from
//! `document-templates` by the sandboxed renderer, stored by core and read only through these
//! routes (C22).
//!
//! - [`generate`]: `POST /{slug}/api/documents` (→ Generate, steps 1–9).
//! - [`read`]: the list, one document, its file and its pages, `DELETE` and `PATCH` (C24–C28).
//! - [`access`]: C24's read decision, one clause set for every route and the list.
//! - [`store`]: the only Rust that names the `document*` tables.

pub(crate) mod access;
pub mod cascade;
pub(crate) mod generate;
pub(crate) mod preview;
pub(crate) mod read;
pub mod retention;
pub(crate) mod store;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::FromRef;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::error::ApiError;
use core_authz::RecordGate;
use core_documents::engine::Renderers;
use core_outbox::Emitter;
use kn_db::TenantId;
use kn_jsonapi::Policy;
use kn_service::Routes;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};

/// The documents' type.
pub const DOCUMENTS: &str = "documents";
/// A viewer page's type.
pub const DOCUMENT_PAGES: &str = "document-pages";
/// The generate and list path.
pub const DOCUMENTS_PATH: &str = "/{slug}/api/documents";
/// One document.
pub const DOCUMENT_PATH: &str = "/{slug}/api/documents/{id}";
/// Its PDF (C26).
pub const FILE_PATH: &str = "/{slug}/api/documents/{id}/file";
/// One viewer page (C27).
pub const PAGE_PATH: &str = "/{slug}/api/documents/{id}/pages/{n}";
/// `GET /{slug}/api/document-template-options` (C30).
pub const OPTIONS_PATH: &str = "/{slug}/api/document-template-options";
/// `POST /{slug}/api/document-previews` (→ Preview).
pub const PREVIEWS_PATH: &str = "/{slug}/api/document-previews";
/// The options' resource type.
pub const TEMPLATE_OPTIONS: &str = "document-template-options";
/// The previews' resource type.
pub const DOCUMENT_PREVIEWS: &str = "document-previews";
/// The permission a preview needs.
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";

/// `GENERATE_DOCUMENTS` (C34).
pub const GENERATE_DOCUMENTS: &str = "GENERATE_DOCUMENTS";
/// `DELETE_DOCUMENTS` (C34).
pub const DELETE_DOCUMENTS: &str = "DELETE_DOCUMENTS";

/// The error codes of the documents routes (`docs/errors.md` → Documents).
pub mod codes {
    /// `422`: no usable template of that key (step 3).
    pub const TEMPLATE_UNAVAILABLE: &str = "DOCUMENT_TEMPLATE_UNAVAILABLE";
    /// `422`: a template path no longer resolves (step 3).
    pub const TEMPLATE_STALE: &str = "DOCUMENT_TEMPLATE_STALE";
    /// `422`: a field used is hidden from the generator (step 4, C11).
    pub const FIELD_HIDDEN: &str = "DOCUMENT_FIELD_HIDDEN";
    /// `422`: a to-one target is not readable (step 7, C11).
    pub const RECORD_HIDDEN: &str = "DOCUMENT_RECORD_HIDDEN";
    /// `422`: a snapshot limit (step 7).
    pub const DATA_TOO_LARGE: &str = "DOCUMENT_DATA_TOO_LARGE";
    /// `422`: the render's input, output, pages or bytes (step 8).
    pub const TOO_LARGE: &str = "DOCUMENT_TOO_LARGE";
    /// `503`: no render slot within the wait (C21).
    pub const RENDER_BUSY: &str = "DOCUMENT_RENDER_BUSY";
    /// `422`: fuel, deadline or stack spent (step 8).
    pub const RENDER_LIMIT: &str = "DOCUMENT_RENDER_LIMIT";
    /// `422`: the guest's closed error (step 8).
    pub const RENDER_FAILED: &str = "DOCUMENT_RENDER_FAILED";
    /// `429`: an hourly generation rate (step 8, C35).
    pub const RATE_LIMITED: &str = "DOCUMENT_RATE_LIMITED";
    /// `422`: the tenant's byte budget (step 9, C23).
    pub const STORAGE_FULL: &str = "DOCUMENTS_STORAGE_FULL";
    /// `504`: past the generation deadline, nothing stored (C38).
    pub const GENERATION_TIMEOUT: &str = "DOCUMENT_GENERATION_TIMEOUT";
    /// `403`: a document never changes.
    pub const IMMUTABLE: &str = "DOCUMENT_IMMUTABLE";
    /// `409`: a signed form document before its `keepUntil` (kn-dev spec p6/17 R33).
    pub const KEPT: &str = "DOCUMENT_KEPT";
    /// `409`: the key names another template or record (step 5).
    pub const IDEMPOTENCY_KEY_REUSED: &str = "IDEMPOTENCY_KEY_REUSED";
}

/// The audit events (C36).
pub(crate) mod events {
    pub(crate) const GENERATED: &str = "document.generated";
    pub(crate) const DOWNLOADED: &str = "document.downloaded";
    pub(crate) const VIEWED: &str = "document.viewed";
    pub(crate) const DELETED: &str = "document.deleted";
}

/// The `documents.*` settings a request reads (C35), each clamped to its definition's range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DocumentSettings {
    pub(crate) max_table_rows: u64,
    pub(crate) max_pages: u64,
    pub(crate) max_pdf_bytes: u64,
    pub(crate) max_data_bytes: u64,
    pub(crate) max_tenant_bytes: u64,
    pub(crate) max_records_used: u64,
    pub(crate) per_user_per_hour: u64,
    pub(crate) per_tenant_per_hour: u64,
    pub(crate) flow_per_tenant_per_hour: u64,
    pub(crate) deadline: Duration,
    pub(crate) viewer_max_pages: u64,
    pub(crate) viewer_dpi: u64,
    pub(crate) render_max_concurrent: u64,
    pub(crate) preview_max_concurrent: u64,
    pub(crate) preview_max_pages: u64,
    pub(crate) slot_wait_ms: u64,
    pub(crate) view_window: Duration,
    pub(crate) request_timeout: Duration,
}

/// The generation deadline (C38): the smaller of `documents.generate.deadline-ms` and
/// `service.shutdown.deadline-ms` less 2000 ms, never below 5000 ms.
pub(crate) fn deadline_of(deadline_ms: u64, shutdown_ms: u64) -> Duration {
    Duration::from_millis(deadline_ms.min(shutdown_ms.saturating_sub(2000)).max(5000))
}

impl DocumentSettings {
    pub(crate) fn of_view(view: &View) -> Self {
        let get = |key: &str, default: u64, min: u64, max: u64| view.u64_or(key, default).clamp(min, max);
        Self {
            max_table_rows: get(core_documents::shape::MAX_TABLE_ROWS, 1000, 1, 5000),
            max_pages: get("documents.max-pages", 100, 1, 1000),
            max_pdf_bytes: get("documents.max-pdf-bytes", 10_485_760, 1_048_576, 52_428_800),
            max_data_bytes: get(core_documents::templates::MAX_DATA_BYTES, 4_194_304, 65_536, 16_777_216),
            max_tenant_bytes: get("documents.max-tenant-bytes", 5_368_709_120, 1, 1_099_511_627_776),
            max_records_used: get(core_documents::shape::MAX_RECORDS_USED, 5000, 1, 20_000),
            per_user_per_hour: get("documents.generate.max-per-user-per-hour", 120, 1, 10_000),
            per_tenant_per_hour: get("documents.generate.max-per-tenant-per-hour", 2000, 1, 100_000),
            flow_per_tenant_per_hour: get("documents.generate.max-flow-per-tenant-per-hour", 2000, 1, 100_000),
            deadline: deadline_of(
                get("documents.generate.deadline-ms", 25_000, 5000, 28_000),
                get("service.shutdown.deadline-ms", 30_000, 1000, 300_000),
            ),
            viewer_max_pages: get("documents.viewer.max-pages", 20, 0, 100),
            viewer_dpi: get("documents.viewer.dpi", 96, 72, 200),
            render_max_concurrent: get("documents.render.max-concurrent-per-tenant", 1, 1, 16),
            preview_max_concurrent: get("documents.preview.max-concurrent-per-tenant", 1, 1, 16),
            preview_max_pages: get("documents.preview.max-pages", 3, 1, 10),
            slot_wait_ms: get("documents.render.slot-wait-ms", 1000, 0, 5000),
            view_window: Duration::from_secs(get("documents.audit.view-window-seconds", 3600, 60, 86_400)),
            request_timeout: Duration::from_secs(get("api.request-timeout-seconds", 25, 1, 29)),
        }
    }

    /// The tenant's values; the platform's when the tenant's view cannot be read.
    pub(crate) async fn of(settings: &Settings, tenant: TenantId) -> (Self, View) {
        let view = match settings.tenant(tenant).await {
            Ok(view) => view,
            Err(_) => settings.platform(),
        };
        (Self::of_view(&view), view)
    }

    /// The snapshot's limits (Generate step 7).
    pub(crate) fn shape_limits(&self) -> core_documents::shape::Limits {
        core_documents::shape::Limits {
            max_table_rows: self.max_table_rows,
            max_records: self.max_records_used,
            max_bytes: self.max_data_bytes,
        }
    }
}

/// The routes' state.
#[derive(Clone)]
pub struct Documents {
    pub(crate) records: RecordsState<RecordGate>,
    pub(crate) emitter: Emitter,
    pub(crate) renderers: Arc<Renderers>,
    pub(crate) previews: Arc<preview::Running>,
    /// Of a report's pages (kn-dev spec p11/05 R28): apart, so neither stops the other.
    pub(crate) report_previews: Arc<preview::Running>,
}

impl Documents {
    /// The state over the record routes' own, the outbox and the renderer.
    pub fn new(records: RecordsState<RecordGate>, emitter: Emitter, renderers: Arc<Renderers>) -> Self {
        Self {
            records,
            emitter,
            renderers,
            previews: Arc::default(),
            report_previews: Arc::default(),
        }
    }

    /// The wire id prefixes of the system collections and the register (kn-dev spec p10/09 R9, R11).
    pub(crate) fn prefixes(&self) -> &core_model::Prefixes {
        self.records.engine().pipeline().registry().prefixes()
    }
}

/// `GET /documents`: the two filters and cursor pages (newest first is a stable key).
pub(crate) const LIST: Policy = Policy::new().filter().cursor();

/// `GET /document-template-options`: one filter, not paged.
pub(crate) const OPTIONS: Policy = Policy::new().filter();

/// Adds the documents routes (→ Routes).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Documents: FromRef<S>,
{
    routes
        .post_api(DOCUMENTS_PATH, &core_api::routes::NONE, generate::generate)
        .get_api(DOCUMENTS_PATH, &LIST, read::list)
        .get_api(DOCUMENT_PATH, &core_api::routes::NONE, read::get)
        .delete_api(DOCUMENT_PATH, &core_api::routes::NONE, read::delete)
        .patch_api(DOCUMENT_PATH, &core_api::routes::NONE, read::patch)
        // Not `get_api`: the answer is a PDF (C26).
        .get(FILE_PATH, read::file)
        .get_api(PAGE_PATH, &core_api::routes::NONE, read::page)
        .get_api(OPTIONS_PATH, &OPTIONS, preview::options)
        .post_api(PREVIEWS_PATH, &core_api::routes::NONE, preview::preview)
}

// ---- Answers ---------------------------------------------------------------------------------

/// A `meta` map.
pub(crate) fn meta(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

/// `404 NOT_FOUND`: one answer for a document or record that does not exist, another
/// tenant's, or one the caller may not read.
pub(crate) fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such document")
}

/// A `422` with `code`, `meta` and, when given, its source pointer.
pub(crate) fn unprocessable(code: &str, detail: &str, pointer: Option<&str>, m: Map<String, Value>) -> ApiError {
    let mut error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail);
    if let Some(pointer) = pointer {
        error = error.with_source(kn_jsonapi::Source::Pointer(pointer.to_owned()));
    }
    if m.is_empty() { error } else { error.with_meta(m) }
}

/// Marks an answer `no-store` (→ Routes: every answer).
pub(crate) fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The wire id of a document (kn-dev spec p10/09 R11, R14).
pub(crate) fn wire(id: uuid::Uuid) -> String {
    core_model::prefixes::register_wire(DOCUMENTS, id)
}

/// The wire id every route serves for `record` of `collection` (kn-dev spec p10/09 R14). A
/// collection that is gone has no prefix, so its record keeps the stored id.
pub(crate) async fn record_wire(
    records: &RecordsState<RecordGate>,
    tx: &mut kn_db::TenantTx<'_>,
    collection: &str,
    record: uuid::Uuid,
) -> Result<String, ApiError> {
    let stored = record.to_string();
    match records
        .engine()
        .resolve(tx, collection, core_query::Fresh::Registry)
        .await
    {
        Ok(resolved) => Ok(resolved.collection.prefixes.wire(collection, &stored)),
        Err(core_query::EngineError::CollectionNotFound(_)) => Ok(stored),
        Err(error) => Err(error.into()),
    }
}

/// A `generatedBy` member (→ The document).
pub(crate) fn generated_by(prefixes: &core_model::Prefixes, user: uuid::Uuid, via: Option<uuid::Uuid>) -> Value {
    let wire = |id: uuid::Uuid| prefixes.wire("users", &id.to_string());
    let mut by = json!({"type": "user", "id": wire(user)});
    if let Some(via) = via {
        by["actorVia"] = json!(wire(via));
    }
    by
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deadline_is_clamped_by_the_shutdown_deadline() {
        assert_eq!(deadline_of(25_000, 30_000), Duration::from_millis(25_000));
        assert_eq!(deadline_of(25_000, 20_000), Duration::from_millis(18_000));
        assert_eq!(deadline_of(25_000, 6000), Duration::from_millis(5000));
    }
}
