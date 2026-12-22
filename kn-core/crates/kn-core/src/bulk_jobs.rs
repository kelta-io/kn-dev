//! Bulk record jobs (spec p6/09, **security path**): a user changes many records of one
//! collection from a CSV, JSON or `.xlsx` file. Every row is written through the record entry
//! as the job's owner, checked again for every row (C2, C3).
//!
//! - [`create`]: `POST /{slug}/api/bulk-jobs` (C5–C8): the checks before the file, the parse
//!   with no transaction, then the generic create with the parsed file as input-only values.
//!   [`selection`] and [`source`] are its other body (kn-dev spec p8/26): a list's selection and
//!   one `ui-record-actions` action, the rows frozen to ids and versions at create.
//! - [`hooks`]: the `bulk-jobs` write rules (C6's count under the bulk lock, cancel, delete).
//! - [`batch`]: the queue kind `core.records.bulk` (C9–C11): one batch per queue job, each row
//!   in its own savepoint as the owner, the progress write and the queue job's completion in
//!   the batch's transaction.
//! - [`results`]: `GET /{slug}/api/bulk-jobs/{id}/results` (C12), JSON:API or CSV.
//! - [`extension`]: the per-reader attributes `fileName`, `columns`, `recordId`, `errors` (C22).
//! - [`retention`]: the job type `core.bulk-jobs.retention` (C15).

pub(crate) mod batch;
pub(crate) mod create;
pub(crate) mod extension;
pub(crate) mod hooks;
pub(crate) mod pace;
pub(crate) mod parse;
pub(crate) mod progress;
pub(crate) mod results;
pub(crate) mod retention;
pub(crate) mod selection;
pub(crate) mod source;
pub(crate) mod store;

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use axum::extract::FromRef;
use core_api::RecordsState;
use core_authz::RecordGate;
use kn_db::TenantId;
use kn_jobs::JobPolicy;
use kn_service::Routes;
use kn_settings::{Settings, View};

pub(crate) use hooks::bind;

/// The jobs' collection.
pub const BULK_JOBS: &str = "bulk-jobs";
/// The results' collection.
pub const BULK_JOB_RESULTS: &str = "bulk-job-results";
/// The queue kind of one batch (C9).
pub const BATCH_KIND: &str = "core.records.bulk";
/// The retention job type (C15).
pub const RETENTION_TYPE: &str = "core.bulk-jobs.retention";
/// The create's path (C5).
pub const JOBS_PATH: &str = "/{slug}/api/bulk-jobs";
/// The results' path (C12).
pub const RESULTS_PATH: &str = "/{slug}/api/bulk-jobs/{id}/results";

/// `422`: the decoded file is over `bulk.max-file-bytes`.
pub const BULK_FILE_TOO_LARGE: &str = "BULK_FILE_TOO_LARGE";
/// `422`: more data rows than `bulk.max-rows`.
pub const BULK_TOO_MANY_ROWS: &str = "BULK_TOO_MANY_ROWS";
/// `409`: an active-job limit (C6).
pub const BULK_JOB_LIMIT: &str = "BULK_JOB_LIMIT";
/// `409`: a cancel of a final job (C14).
pub const BULK_JOB_FINAL: &str = "BULK_JOB_FINAL";
/// `409`: a delete of an active job (C14).
pub const BULK_JOB_ACTIVE: &str = "BULK_JOB_ACTIVE";
/// `503`: too many creates parse at once in this process (C5).
pub const BULK_BUSY: &str = "BULK_BUSY";

/// The cancelled status.
pub(crate) const CANCELLED: &str = "CANCELLED";
/// The audit events (C16).
pub(crate) const CREATED: &str = "bulk-job.created";
pub(crate) const CANCELLED_EVENT: &str = "bulk-job.cancelled";
pub(crate) const FINISHED: &str = "bulk-job.finished";

/// The input-only values the create route hands the write (C5): the parsed file. None is a
/// field a body may send.
pub(crate) mod input {
    pub(crate) const FORMAT: &str = "format";
    pub(crate) const FILE_BYTES: &str = "fileBytes";
    pub(crate) const ROWS_TOTAL: &str = "rowsTotal";
    pub(crate) const COLLECTION_REF: &str = "collectionRef";
    pub(crate) const CREDENTIAL: &str = "credential";
    pub(crate) const FILE_NAME: &str = "fileName";
    pub(crate) const COLUMNS: &str = "columns";
    pub(crate) const ROWS: &str = "rows";
    /// A selection job (kn-dev spec p8/26 R13): the action's name, where its rows came from
    /// (`ids` or `query`) and the action's config as frozen at create.
    pub(crate) const ACTION: &str = "action";
    pub(crate) const SOURCE_KIND: &str = "sourceKind";
    pub(crate) const ACTION_CONFIG: &str = "actionConfig";
}

/// The permission a selection job's owner needs, in place of [`BULK_RECORD_JOBS`] (kn-dev spec
/// p8/26 R9).
pub const RUN_BULK_ACTIONS: &str = "RUN_BULK_ACTIONS";
/// The permission a file job's owner needs (C4).
pub const BULK_RECORD_JOBS: &str = "BULK_RECORD_JOBS";

/// The `bulk.*` settings (C13), read live: per request or per batch.
#[derive(Clone, Debug)]
pub(crate) struct BulkSettings {
    pub(crate) max_rows: u64,
    pub(crate) max_columns: u64,
    pub(crate) max_file_bytes: u64,
    pub(crate) max_active_jobs: u64,
    pub(crate) max_active_jobs_per_user: u64,
    pub(crate) rows_per_second: u64,
    pub(crate) batch_size: u64,
    pub(crate) batch_max: Duration,
    pub(crate) batch_timeout: Duration,
    pub(crate) retry_max_attempts: u32,
    pub(crate) retry_backoff: Duration,
    pub(crate) cancel_lock_timeout: Duration,
    pub(crate) max_concurrent_creates: u64,
    pub(crate) xlsx_max_uncompressed_bytes: u64,
    pub(crate) xlsx_max_entries: u64,
}

impl BulkSettings {
    /// The values of `view`, each clamped to its definition's range.
    pub(crate) fn of_view(view: &View) -> Self {
        let get = |key: &str, default: u64, min: u64, max: u64| view.u64_or(key, default).clamp(min, max);
        Self {
            max_rows: get("bulk.max-rows", 10_000, 1, 100_000),
            max_columns: get("bulk.max-columns", 200, 1, 1_000),
            max_file_bytes: get("bulk.max-file-bytes", 10_485_760, 1, 52_428_800),
            max_active_jobs: get("bulk.max-active-jobs", 2, 1, 20),
            max_active_jobs_per_user: get("bulk.max-active-jobs-per-user", 2, 1, 20),
            rows_per_second: get("bulk.rows-per-second", 100, 1, 1_000),
            batch_size: get("bulk.batch-size", 200, 1, 1_000),
            batch_max: Duration::from_secs(get("bulk.batch-max-seconds", 10, 1, 60)),
            batch_timeout: Duration::from_secs(get("bulk.batch-timeout-seconds", 60, 5, 300)),
            retry_max_attempts: u32::try_from(get("bulk.batch-retry.max-attempts", 5, 1, 20)).unwrap_or(5),
            retry_backoff: Duration::from_secs(get("bulk.batch-retry.backoff-seconds", 5, 1, 300)),
            cancel_lock_timeout: Duration::from_millis(get("bulk.cancel-lock-timeout-ms", 15_000, 100, 60_000)),
            max_concurrent_creates: get("bulk.max-concurrent-creates", 2, 1, 64),
            xlsx_max_uncompressed_bytes: get("bulk.xlsx.max-uncompressed-bytes", 104_857_600, 1_048_576, 524_288_000),
            xlsx_max_entries: get("bulk.xlsx.max-entries", 10_000, 10, 100_000),
        }
    }

    /// The tenant's effective values; the platform's when the tenant's view cannot be read.
    pub(crate) async fn of(settings: &Settings, tenant: TenantId) -> Self {
        match settings.tenant(tenant).await {
            Ok(view) => Self::of_view(&view),
            Err(_) => Self::of_view(&settings.platform()),
        }
    }

    /// The batch queue kind's policy (C11). The batch handler enforces `bulk.batch-timeout-seconds`
    /// itself, so a timed-out batch is rolled back and retried like a busy one (it counts an
    /// attempt); the queue's own timeout, [`BATCH_TIMEOUT_GRACE`] later, is only the backstop.
    pub(crate) fn policy(&self) -> JobPolicy {
        JobPolicy {
            max_attempts: self.retry_max_attempts,
            backoff: self.retry_backoff,
            timeout: self.batch_timeout + BATCH_TIMEOUT_GRACE,
        }
    }

    /// The parse's limits (C8).
    pub(crate) fn parse_limits(&self) -> parse::Limits {
        parse::Limits {
            max_rows: self.max_rows,
            max_columns: self.max_columns,
            xlsx_max_uncompressed_bytes: self.xlsx_max_uncompressed_bytes,
            xlsx_max_entries: self.xlsx_max_entries,
        }
    }
}

/// How long after the batch's own timeout (C11) the queue's timeout cancels it: the queue gives
/// up on its first timeout (spec p3/01 C11), so the handler's must fire first.
pub(crate) const BATCH_TIMEOUT_GRACE: Duration = Duration::from_secs(5);

/// The routes' state: the record routes' and this process's count of creates parsing (C5).
#[derive(Clone)]
pub struct BulkJobs {
    pub(crate) records: RecordsState<RecordGate>,
    pub(crate) parsing: Arc<AtomicU64>,
}

impl BulkJobs {
    /// The state over the record routes' own.
    pub fn new(records: RecordsState<RecordGate>) -> Self {
        Self {
            records,
            parsing: Arc::new(AtomicU64::new(0)),
        }
    }
}

/// Adds the create, the list and the results routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    BulkJobs: FromRef<S>,
    RecordsState<RecordGate>: FromRef<S>,
{
    routes
        .post_api(JOBS_PATH, &core_api::routes::NONE, create::create)
        // C1: the list is the generic read. The create's own path would otherwise answer a `GET`
        // `405`, since a static path wins over `/{slug}/api/{collection}` for every method.
        .get_api(JOBS_PATH, &core_api::routes::LIST, list)
        // Not `get_api`: the route answers CSV too, so it negotiates `Accept` itself (C12).
        .get(RESULTS_PATH, results::results)
}

/// `GET /{slug}/api/bulk-jobs`: the generic list of the collection (C1).
async fn list(
    state: axum::extract::State<RecordsState<RecordGate>>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    axum::extract::Path(slug): axum::extract::Path<String>,
) -> axum::response::Response {
    let path = axum::extract::Path((slug, BULK_JOBS.to_owned()));
    core_api::records::list::<RecordGate>(state, request_id, head, path).await
}
