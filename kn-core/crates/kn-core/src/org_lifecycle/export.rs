//! Kn-dev spec p9/12 R30–R34: an offboarding's export, the queue kind
//! [`super::offboardings::EXPORT_KIND`].
//!
//! The job runs in the requester's context at the root (R30, 06 R2): every page is one queue job,
//! a new hop of that context, so a requester whose root assignment ends meanwhile ends the export
//! (`ORG_CONTEXT_ENDED`, through [`kn_jobs::Handler::give_up`]). Its first job waits until every
//! transaction that held an id when the start committed has ended (the quiesce, R30). Each later
//! job is one page: it locks the offboarding `FOR UPDATE`, stops unless it is still `EXPORTING`
//! with the cursor the job was enqueued for (R57), reads up to [`PAGE`] rows of one content
//! through that content's own read path as the requester (R31: `core_api::records::export_list`,
//! or the documents' own decision), appends them to the content's open part as one more gzip
//! member, commits the cursor on the row and enqueues the next page. The last page writes the
//! manifest (part 0, RFC 8785) and moves the row to `EXPORTED` (R32, R33).
//!
//! Which rows a content holds, and how many (`stored`, R33), is read under the root binding
//! [`COUNT_LABEL`], so no read rule of the requester hides a row from the count: a row the
//! requester cannot read is then missing from `rows`, and the export is incomplete.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::time::{Duration, Instant};

use core_api::RecordsState;
use core_api::records::{ExportList, Gate as _};
use core_authz::RecordGate;
use core_org_tree::lifecycle::status;
use futures::future::BoxFuture;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{OrgNodeExportFailed, OrgNodeExportReady};
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobQueue, NewJob, Outcome};
use kn_outbox::PendingReceipt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::OFFBOARDINGS;
use super::blockers;
use super::offboardings::EXPORT_KIND;
use crate::documents::{access, read as documents_read, store as documents_store};

/// The rows of one page.
pub const PAGE: usize = 100;
/// A part's compressed size past which the next page opens a new part (R32: at most 8 MiB; a
/// page is small, so a part ends at most one page past it).
pub const PART_BYTES: usize = 7 * 1024 * 1024;
/// R30's poll.
const POLL: Duration = Duration::from_millis(100);
/// R30: the quiesce's bound.
pub const QUIESCE_KEY: &str = "org-tree.offboarding.quiesce-timeout-ms";
const QUIESCE_DEFAULT: u64 = 60_000;
/// R34: the tenant's held export bytes.
pub const MAX_TENANT_BYTES_KEY: &str = "org-tree.exports.max-tenant-bytes";
const MAX_TENANT_BYTES_DEFAULT: u64 = 2_147_483_648;
/// The root binding that reads what S holds (R33's `stored`) and the quiesce horizon.
pub const COUNT_LABEL: &str = "kn-core:org_lifecycle/export";

/// R34's error codes.
pub mod codes {
    /// The quiesce passed its bound.
    pub const EXPORT_BUSY: &str = "EXPORT_BUSY";
    /// The tenant's held exports passed `org-tree.exports.max-tenant-bytes`.
    pub const EXPORT_TOO_LARGE: &str = "EXPORT_TOO_LARGE";
    /// The requester's context ended (06 R3).
    pub const ORG_CONTEXT_ENDED: &str = "ORG_CONTEXT_ENDED";
    /// Anything else the export could not survive.
    pub const EXPORT_ERROR: &str = "EXPORT_ERROR";
}

/// The audits of R34.
const READY: &str = "org-node.export-ready";
const FAILED: &str = "org-node.export-failed";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// One content of the export, in its order (R31).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// `org-nodes`.
    Nodes,
    /// `org-assignments`, with each profile's name.
    Assignments,
    /// `users` holding an assignment at S.
    Users,
    /// `setting-values` at S's nodes.
    Settings,
    /// The records of one user collection with `treeScope: node`.
    Records(String),
    /// `documents` at S's nodes, and each one's PDF.
    Documents,
}

impl Content {
    /// The manifest's `contents[].part` (R32).
    pub fn part(&self) -> String {
        match self {
            Content::Nodes => "nodes".into(),
            Content::Assignments => "assignments".into(),
            Content::Users => "users".into(),
            Content::Settings => "settings".into(),
            Content::Records(collection) => format!("records/{collection}"),
            Content::Documents => "documents".into(),
        }
    }

    /// The name of the content's `k`-th part (k from 1).
    pub fn file(&self, k: u32) -> String {
        match self {
            Content::Records(collection) => format!("records/{collection}/{k}.ndjson.gz"),
            other if k <= 1 => format!("{}.ndjson.gz", other.part()),
            other => format!("{}-{k}.ndjson.gz", other.part()),
        }
    }

    /// The collection read through the record routes (`None`: the documents' own read).
    fn collection(&self) -> Option<&str> {
        match self {
            Content::Nodes => Some("org-nodes"),
            Content::Assignments => Some("org-assignments"),
            Content::Users => Some("users"),
            Content::Settings => Some("setting-values"),
            Content::Records(collection) => Some(collection),
            Content::Documents => None,
        }
    }

    /// The table, its node column and the id the content selects.
    fn source(&self, tx: &TenantTx<'_>) -> Result<(String, &'static str, &'static str), BoxError> {
        Ok(match self {
            Content::Nodes => ("org_node".into(), "id", "x.id"),
            Content::Assignments => ("org_assignment".into(), "org_node_id", "x.id"),
            Content::Users => ("org_assignment".into(), "org_node_id", "x.user_id"),
            Content::Settings => ("setting_value".into(), "org_node_id", "x.id"),
            Content::Records(collection) => (tx.user_table(collection)?.quoted(), kn_db::ORG_NODE_COLUMN, "x.id"),
            Content::Documents => ("document".into(), "org_node_id", "x.id"),
        })
    }
}

/// The plan of contents: the fixed ones, then each node collection by name, then documents.
pub fn plan(collections: &[String]) -> Vec<Content> {
    let mut plan = vec![Content::Nodes, Content::Assignments, Content::Users, Content::Settings];
    plan.extend(collections.iter().cloned().map(Content::Records));
    plan.push(Content::Documents);
    plan
}

/// The export's progress, kept on the offboarding row (R30, R57).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cursor {
    /// When the quiesce ended: the manifest's `startedAt`.
    pub started_at: Option<String>,
    /// The node collections, fixed at the start.
    pub collections: Vec<String>,
    /// The content being read: an index into [`plan`].
    pub step: usize,
    /// The last id read of that content.
    pub after: Option<Uuid>,
    /// Its rows at the start of its first page (R33's `stored`).
    pub stored: Option<u64>,
    /// Its rows read so far.
    pub rows: u64,
    /// Its fields the requester's read left out.
    pub hidden: BTreeSet<String>,
    /// Its open part (`n`), and that part's index within the content.
    pub open: Option<i32>,
    /// The content's part index.
    pub k: u32,
    /// The last part number used.
    pub n: i32,
    /// The finished contents (`contents[]`).
    pub contents: Vec<Value>,
}

/// The phase column: the quiesce is not done yet, or the pages run.
const PHASE_QUIESCE: &str = "quiesce";
const PHASE_PAGES: &str = "pages";

const ROW: &str = "SELECT org_node_id, status, phase, cursor, requested_by, requested_assignment_id \
     FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2";
const LOCK: &str = "SELECT org_node_id, status, phase, cursor, requested_by, requested_assignment_id \
     FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2 FOR UPDATE";
const SAVE: &str = "UPDATE org_node_offboarding SET phase = $3, cursor = $4, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'EXPORTING'";
const NODE_COLLECTIONS: &str = "SELECT name FROM collection WHERE tenant_id = $1 AND tree_scope = 'node' \
     AND system_collection IS NOT TRUE ORDER BY name";
const NEW_PART: &str = "INSERT INTO org_node_export_part \
     (tenant_id, offboarding_id, n, name, kind, media_type, bytes, sha256, rows) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
const APPEND: &str = "UPDATE org_node_export_part SET bytes = bytes || $4, rows = rows + $5 \
     WHERE tenant_id = $1 AND offboarding_id = $2 AND n = $3 RETURNING octet_length(bytes)";
const HELD: &str =
    "SELECT coalesce(sum(octet_length(bytes)), 0)::bigint FROM org_node_export_part WHERE tenant_id = $1";
const TENANT_LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended('kn-org-node-export:' || $1::text, 0))";
const PARTS: &str = "SELECT n, name, kind, media_type, rows FROM org_node_export_part \
     WHERE tenant_id = $1 AND offboarding_id = $2 AND n > 0 ORDER BY n";
const PART_BYTES_OF: &str =
    "SELECT bytes FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2 AND n = $3";
const SET_DIGEST: &str =
    "UPDATE org_node_export_part SET sha256 = $4 WHERE tenant_id = $1 AND offboarding_id = $2 AND n = $3";
const DELETE_PARTS: &str = "DELETE FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2";
const EXPORTED: &str = "UPDATE org_node_offboarding SET status = 'EXPORTED', blockers = $3, phase = NULL, \
     cursor = '{}'::jsonb, export_ready_at = now(), updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'EXPORTING' RETURNING id";
const FAIL: &str = "UPDATE org_node_offboarding SET status = 'EXPORT_FAILED', error_code = $3, phase = NULL, \
     cursor = '{}'::jsonb, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'EXPORTING' RETURNING org_node_id";

/// The offboarding's row as a page reads it.
struct Row {
    node: Uuid,
    status: String,
    phase: Option<String>,
    cursor: Value,
    requester: Uuid,
    assignment: Uuid,
}

type RowTuple = (Uuid, String, Option<String>, Value, Uuid, Uuid);

fn row_of(t: RowTuple) -> Row {
    Row {
        node: t.0,
        status: t.1,
        phase: t.2,
        cursor: t.3,
        requester: t.4,
        assignment: t.5,
    }
}

/// The job's offboarding id.
fn offboarding_of(job: &Job) -> Option<Uuid> {
    job.payload
        .get("offboardingId")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// The next page's job: the same offboarding and the cursor it must find.
fn next_job(id: Uuid, cursor: &Value) -> NewJob {
    NewJob::new(EXPORT_KIND, json!({"offboardingId": id, "cursor": cursor}))
}

/// One gzip member of `lines`.
fn gzip(lines: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(lines)?;
    encoder.finish()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// The SHA-256 of `bytes`, lower-case hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The fields of `collection` a reader with `readable` leaves out (R33): every field it does not
/// read, the server-only ones excepted (never served to anyone).
fn hidden_of(collection: &core_model::Collection, readable: &BTreeSet<String>) -> BTreeSet<String> {
    collection
        .fields
        .iter()
        .filter(|f| !f.spec.server_only && f.name() != "id" && !readable.contains(f.name()))
        .map(|f| f.name().to_owned())
        .collect()
}

/// The handler of [`EXPORT_KIND`].
#[derive(Clone)]
pub struct Export {
    records: RecordsState<RecordGate>,
    queue: JobQueue,
}

impl std::fmt::Debug for Export {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Export").finish_non_exhaustive()
    }
}

/// How a page ended.
enum Paged {
    /// Nothing to do: the row moved on, or the job is stale.
    Stale,
    /// The next page is queued.
    Next,
    /// The export is `EXPORTED`.
    Done,
    /// It must fail with this code.
    Failed(&'static str),
}

impl Export {
    /// The handler over the record routes' state and the core queue.
    pub fn new(records: RecordsState<RecordGate>) -> Self {
        Self {
            records,
            queue: core_jobs::engine::queue(),
        }
    }

    async fn row(&self, tenant: &TenantScope, binding: NodeBinding, id: Uuid) -> Result<Option<Row>, BoxError> {
        let mut tx = self.records.db().begin_tenant_read(tenant, binding).await?;
        let row: Option<RowTuple> = sqlx::query_as(ROW)
            .bind(tenant.id().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(row.map(row_of))
    }

    async fn lock(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Row>, BoxError> {
        let row: Option<RowTuple> = sqlx::query_as(LOCK)
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
        Ok(row.map(row_of))
    }

    /// R30's wait: the horizon read once, then polled, each read its own read-only transaction
    /// holding no id. `false` past the bound.
    async fn quiesce(&self, tenant: &TenantScope) -> Result<bool, BoxError> {
        let view = self
            .records
            .settings()
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.records.settings().platform());
        let bound = Duration::from_millis(view.u64_or(QUIESCE_KEY, QUIESCE_DEFAULT).clamp(1_000, 600_000));
        let binding = NodeBinding::root("kn-core:org_lifecycle/export");
        let horizon: String = {
            let mut tx = self.records.db().begin_tenant_read(tenant, binding).await?;
            let xmax = sqlx::query_scalar("SELECT pg_snapshot_xmax(pg_current_snapshot())::text")
                .fetch_one(tx.conn())
                .await?;
            tx.commit().await?;
            xmax
        };
        let started = Instant::now();
        loop {
            let mut tx = self.records.db().begin_tenant_read(tenant, binding).await?;
            let passed: bool = sqlx::query_scalar("SELECT pg_snapshot_xmin(pg_current_snapshot()) >= $1::xid8")
                .bind(&horizon)
                .fetch_one(tx.conn())
                .await?;
            tx.commit().await?;
            if passed {
                return Ok(true);
            }
            if started.elapsed() >= bound {
                return Ok(false);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// The first job: the quiesce, then the cursor and the first page's job.
    async fn start(&self, job: &Job, id: Uuid) -> Result<Paged, BoxError> {
        if !self.quiesce(&job.tenant).await? {
            return Ok(Paged::Failed(codes::EXPORT_BUSY));
        }
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let Some(row) = Self::lock(&mut tx, id).await? else {
            return Ok(Paged::Stale);
        };
        if row.status != status::EXPORTING || row.phase.as_deref() == Some(PHASE_PAGES) {
            return Ok(Paged::Stale);
        }
        let collections: Vec<String> = sqlx::query_scalar(NODE_COLLECTIONS)
            .bind(job.tenant.id().as_uuid())
            .fetch_all(tx.conn())
            .await?;
        let cursor = serde_json::to_value(Cursor {
            started_at: Some(jiff::Timestamp::now().to_string()),
            collections,
            ..Cursor::default()
        })?;
        self.save_and_next(tx, job, id, &cursor, Vec::new()).await?;
        Ok(Paged::Next)
    }

    async fn save_and_next(
        &self,
        mut tx: TenantTx<'_>,
        job: &Job,
        id: Uuid,
        cursor: &Value,
        pending: Vec<PendingReceipt>,
    ) -> Result<(), BoxError> {
        sqlx::query(SAVE)
            .bind(job.tenant.id().as_uuid())
            .bind(id)
            .bind(PHASE_PAGES)
            .bind(cursor)
            .execute(tx.conn())
            .await?;
        // R30: the next page is a new hop of the same context.
        self.queue.enqueue(&mut tx, job.context(), next_job(id, cursor)).await?;
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        self.queue.wake();
        Ok(())
    }

    /// The ids of `content` in S after `after`, and (on its first page) how many S holds, read
    /// under the root binding [`COUNT_LABEL`].
    async fn ids(
        &self,
        tenant: &TenantScope,
        node: Uuid,
        content: &Content,
        after: Option<Uuid>,
        count: bool,
        limit: usize,
    ) -> Result<(Vec<Uuid>, Option<u64>), BoxError> {
        let mut tx = self
            .records
            .db()
            .begin_tenant_read(tenant, NodeBinding::root("kn-core:org_lifecycle/export"))
            .await?;
        let (table, column, id) = content.source(&tx)?;
        let select = |what: &str| {
            let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT {what} FROM {table} AS x JOIN org_node_closure c \
                 ON c.tenant_id = x.tenant_id AND c.descendant_id = x.{column} AND c.ancestor_id = "
            ));
            qb.push_bind(node)
                .push(" WHERE x.tenant_id = ")
                .push_bind(tenant.id().as_uuid());
            qb
        };
        let stored = if count {
            let mut qb = select(&format!("count(DISTINCT {id})"));
            let n: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
            Some(u64::try_from(n).unwrap_or_default())
        } else {
            None
        };
        let mut qb = select(&format!("DISTINCT {id}"));
        qb.push(format!(" AND {id} > "))
            .push_bind(after.unwrap_or(Uuid::nil()))
            .push(" ORDER BY 1 LIMIT ")
            .push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
        let ids: Vec<Uuid> = qb.build_query_scalar().fetch_all(tx.conn()).await?;
        tx.commit().await?;
        Ok((ids, stored))
    }

    /// One page: `content`'s rows of `ids` as the requester, as NDJSON, with the fields its
    /// read left out, and the PDFs of the documents it reads.
    async fn read_page(
        &self,
        tx: &mut TenantTx<'_>,
        identity: &core_authz::records::Identity,
        ready: &core_api::records::ToolReady,
        job: &Job,
        content: &Content,
        ids: &[Uuid],
    ) -> Result<(Vec<Value>, BTreeSet<String>, Vec<(Uuid, Vec<u8>)>), core_api::ApiError> {
        let slug = identity.slug().to_owned();
        let Some(collection) = content.collection() else {
            return self.documents_page(tx, identity, &slug, ids).await;
        };
        let resolved = self
            .records
            .engine()
            .resolve(tx, collection, core_query::Fresh::Registry)
            .await
            .map_err(core_api::ApiError::from)?;
        let joined = ids
            .iter()
            .map(|id| resolved.collection.prefixes.wire(collection, &id.to_string()))
            .collect::<Vec<_>>()
            .join(",");
        let params = vec![
            ("filter[id][in]".to_owned(), joined),
            ("sort".to_owned(), "id".to_owned()),
            ("page[size]".to_owned(), ids.len().max(1).to_string()),
        ];
        let document = core_api::records::export_list(
            &self.records,
            identity,
            ready,
            tx,
            &ExportList {
                slug: &slug,
                collection,
                params,
                request: job.id,
            },
        )
        .await?;
        let mut rows: Vec<Value> = document
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for row in &mut rows {
            if let Some(object) = row.as_object_mut() {
                object.remove("links");
            }
        }
        // R33: the fields the requester's read leaves out.
        let hidden =
            match core_api::records::reader_projection(&self.records, identity, tx, &resolved.collection).await? {
                Some(projection) if !rows.is_empty() => {
                    let readable: BTreeSet<String> = resolved
                        .collection
                        .fields
                        .iter()
                        .map(|f| f.name().to_owned())
                        .filter(|name| projection.reads(name))
                        .collect();
                    hidden_of(&resolved.collection, &readable)
                }
                _ => BTreeSet::new(),
            };
        if *content == Content::Assignments {
            self.profile_names(tx, identity, ready, job, &slug, &mut rows).await?;
        }
        Ok((rows, hidden, Vec::new()))
    }

    /// R31: each assignment with its profile's `name`, read through the `profiles` read.
    async fn profile_names(
        &self,
        tx: &mut TenantTx<'_>,
        identity: &core_authz::records::Identity,
        ready: &core_api::records::ToolReady,
        job: &Job,
        slug: &str,
        rows: &mut [Value],
    ) -> Result<(), core_api::ApiError> {
        let profile_of = |row: &Value| {
            row.pointer("/relationships/profile/data/id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let ids: BTreeSet<String> = rows.iter().filter_map(profile_of).collect();
        if ids.is_empty() {
            return Ok(());
        }
        let document = core_api::records::export_list(
            &self.records,
            identity,
            ready,
            tx,
            &ExportList {
                slug,
                collection: "profiles",
                params: vec![
                    (
                        "filter[id][in]".to_owned(),
                        ids.iter().cloned().collect::<Vec<_>>().join(","),
                    ),
                    ("page[size]".to_owned(), ids.len().to_string()),
                ],
                request: job.id,
            },
        )
        .await?;
        let names: Map<String, Value> = document
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| {
                Some((
                    p.get("id")?.as_str()?.to_owned(),
                    p.pointer("/attributes/name")?.clone(),
                ))
            })
            .collect();
        for row in rows.iter_mut() {
            if let Some(name) = profile_of(row).and_then(|id| names.get(&id).cloned())
                && let Some(meta) = row.as_object_mut()
            {
                meta.entry("meta")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .map(|m| m.insert("profileName".into(), name));
            }
        }
        Ok(())
    }

    /// R31: the documents of `ids` the requester reads (C24's decision), with their PDFs.
    async fn documents_page(
        &self,
        tx: &mut TenantTx<'_>,
        identity: &core_authz::records::Identity,
        slug: &str,
        ids: &[Uuid],
    ) -> Result<(Vec<Value>, BTreeSet<String>, Vec<(Uuid, Vec<u8>)>), core_api::ApiError> {
        let gate = self.records.gate();
        let caller = gate.caller(identity, tx).await?;
        access::user_of(&caller)?;
        let internal = |e: sqlx::Error| core_api::ApiError::internal(&e);
        let mut found = Vec::new();
        for id in ids {
            if let Some(row) = documents_store::by_id(tx, *id).await.map_err(internal)? {
                found.push(row);
            }
        }
        let reader = access::Reader {
            gate,
            caller: &caller,
            engine: access::engine_of(&self.records, identity, &caller),
        };
        let decisions = access::decide(&reader, tx, &found).await?;
        let mut rows = Vec::new();
        let mut files = Vec::new();
        for (row, decision) in found.iter().zip(decisions) {
            if !decision.reads() {
                continue;
            }
            let mut resource = {
                let records = &self.records;
                let record = crate::documents::record_wire(records, tx, &row.collection, row.record).await?;
                documents_read::resource(records.engine().pipeline().registry().prefixes(), slug, row, &record)
            };
            if let Some(object) = resource.as_object_mut() {
                object.remove("links");
            }
            rows.push(resource);
            if let Some(pdf) = documents_store::content(tx, row.id).await.map_err(internal)? {
                files.push((row.id, pdf));
            }
        }
        Ok((rows, BTreeSet::new(), files))
    }

    /// R34: under the tenant's lock, whether `adding` more bytes stay within the cap.
    async fn within_cap(&self, tx: &mut TenantTx<'_>, adding: usize) -> Result<bool, BoxError> {
        let tenant = tx.tenant().as_uuid();
        let view = self
            .records
            .settings()
            .tenant(tx.tenant())
            .await
            .unwrap_or_else(|_| self.records.settings().platform());
        let cap = view
            .u64_or(MAX_TENANT_BYTES_KEY, MAX_TENANT_BYTES_DEFAULT)
            .clamp(1_048_576, 68_719_476_736);
        sqlx::query(TENANT_LOCK).bind(tenant).execute(tx.conn()).await?;
        let held: i64 = sqlx::query_scalar(HELD).bind(tenant).fetch_one(tx.conn()).await?;
        let held = u64::try_from(held).unwrap_or_default();
        Ok(held.saturating_add(u64::try_from(adding).unwrap_or(u64::MAX)) <= cap)
    }

    /// One page of the content the cursor names.
    async fn page(&self, job: &Job, id: Uuid) -> Result<Paged, BoxError> {
        let Some(row) = self.row(&job.tenant, job.binding(), id).await? else {
            return Ok(Paged::Stale);
        };
        if row.status != status::EXPORTING {
            return Ok(Paged::Stale);
        }
        // A job whose cursor the row no longer holds is stale (a retry after a commit).
        if job.payload.get("cursor").is_some_and(|c| *c != row.cursor) {
            return Ok(Paged::Stale);
        }
        let mut cursor: Cursor = serde_json::from_value(row.cursor.clone()).unwrap_or_default();
        let plan = plan(&cursor.collections);
        let gate = self.records.gate();
        let tenant_id = job.tenant.id();
        // R30: the requester reads as its root assignment (06 R18's run identity).
        let Some(identity) = gate.bound_run_identity(
            tenant_id,
            row.requester,
            None,
            kn_service::assertion::Binding {
                node: tenant_id.as_uuid(),
                assignment: row.assignment,
            },
        ) else {
            return Ok(Paged::Failed(codes::ORG_CONTEXT_ENDED));
        };
        let ready = match core_api::records::tool_ready(&self.records, &identity).await {
            Ok(ready) => ready,
            Err(e) if e.status() == axum::http::StatusCode::SERVICE_UNAVAILABLE => {
                return Err(Box::new(std::io::Error::other(e.code().to_owned())));
            }
            Err(_) => return Ok(Paged::Failed(codes::ORG_CONTEXT_ENDED)),
        };
        if cursor.step >= plan.len() {
            return self.finish(job, id, &row, &cursor).await;
        }
        let content = plan[cursor.step].clone();
        let (ids, stored) = self
            .ids(
                &job.tenant,
                row.node,
                &content,
                cursor.after,
                cursor.stored.is_none(),
                PAGE,
            )
            .await?;
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let Some(locked) = Self::lock(&mut tx, id).await? else {
            return Ok(Paged::Stale);
        };
        // R57: a cancel that won holds the row first; the page writes nothing.
        if locked.status != status::EXPORTING || locked.cursor != row.cursor {
            return Ok(Paged::Stale);
        }
        if let Some(stored) = stored {
            cursor.stored = Some(stored);
        }
        let (rows, hidden, files) = if ids.is_empty() {
            (Vec::new(), BTreeSet::new(), Vec::new())
        } else {
            match self.read_page(&mut tx, &identity, &ready, job, &content, &ids).await {
                Ok(read) => read,
                Err(e) if e.status() == axum::http::StatusCode::SERVICE_UNAVAILABLE => {
                    return Err(Box::new(std::io::Error::other(e.code().to_owned())));
                }
                // A read the requester may not make exports nothing of the content: R33 counts it.
                Err(e) if e.status().is_client_error() => (Vec::new(), BTreeSet::new(), Vec::new()),
                Err(e) => return Err(Box::new(std::io::Error::other(format!("{}: {}", e.code(), e.status())))),
            }
        };
        let tenant = tenant_id.as_uuid();
        if !rows.is_empty() {
            let mut lines = Vec::new();
            for row in &rows {
                serde_json::to_writer(&mut lines, row)?;
                lines.push(b'\n');
            }
            let member = gzip(&lines)?;
            if !self.within_cap(&mut tx, member.len()).await? {
                drop(tx);
                return Ok(Paged::Failed(codes::EXPORT_TOO_LARGE));
            }
            let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
            let appended: Option<i32> = match cursor.open {
                Some(n) => {
                    let size: i32 = sqlx::query_scalar(APPEND)
                        .bind(tenant)
                        .bind(id)
                        .bind(n)
                        .bind(&member)
                        .bind(count)
                        .fetch_one(tx.conn())
                        .await?;
                    Some(size)
                }
                None => None,
            };
            match appended {
                Some(size) if usize::try_from(size).unwrap_or(usize::MAX) >= PART_BYTES => cursor.open = None,
                Some(_) => {}
                None => {
                    cursor.k += 1;
                    cursor.n += 1;
                    sqlx::query(NEW_PART)
                        .bind(tenant)
                        .bind(id)
                        .bind(cursor.n)
                        .bind(content.file(cursor.k))
                        .bind("ndjson")
                        .bind("application/gzip")
                        .bind(&member)
                        .bind(sha256(&member))
                        .bind(count)
                        .execute(tx.conn())
                        .await?;
                    cursor.open = Some(cursor.n);
                }
            }
            cursor.rows += u64::try_from(rows.len()).unwrap_or_default();
            cursor.hidden.extend(hidden);
        }
        for (document, pdf) in files {
            if !self.within_cap(&mut tx, pdf.len()).await? {
                drop(tx);
                return Ok(Paged::Failed(codes::EXPORT_TOO_LARGE));
            }
            cursor.n += 1;
            sqlx::query(NEW_PART)
                .bind(tenant)
                .bind(id)
                .bind(cursor.n)
                .bind(format!("documents/{}.pdf", crate::documents::wire(document)))
                .bind("file")
                .bind("application/pdf")
                .bind(&pdf)
                .bind(sha256(&pdf))
                .bind(1_i64)
                .execute(tx.conn())
                .await?;
        }
        cursor.after = ids.last().copied();
        if ids.len() < PAGE {
            // The content is read: its line in `contents`, and the next content.
            cursor.contents.push(json!({
                "part": content.part(),
                "rows": cursor.rows,
                "stored": cursor.stored.unwrap_or_default(),
                "hiddenFields": cursor.hidden.iter().collect::<Vec<_>>(),
            }));
            cursor.step += 1;
            cursor.after = None;
            cursor.stored = None;
            cursor.rows = 0;
            cursor.hidden.clear();
            cursor.open = None;
            cursor.k = 0;
        }
        let saved = serde_json::to_value(&cursor)?;
        self.save_and_next(tx, job, id, &saved, Vec::new()).await?;
        Ok(Paged::Next)
    }

    /// The last job: each part's digest, the blockers, the manifest, `EXPORTED` (R32–R34, R39).
    async fn finish(&self, job: &Job, id: Uuid, row: &Row, cursor: &Cursor) -> Result<Paged, BoxError> {
        let tenant = job.tenant.id().as_uuid();
        let found = {
            let mut tx = self
                .records
                .db()
                .begin_tenant_read(&job.tenant, NodeBinding::root("offboarding-blockers"))
                .await?;
            let found = blockers::find(
                &mut tx,
                self.records.engine().pipeline().registry(),
                self.records.settings(),
                row.node,
            )
            .await?;
            tx.commit().await?;
            found
        };
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let Some(locked) = Self::lock(&mut tx, id).await? else {
            return Ok(Paged::Stale);
        };
        if locked.status != status::EXPORTING || locked.cursor != row.cursor {
            return Ok(Paged::Stale);
        }
        let listed: Vec<(i32, String, String, String, i64)> =
            sqlx::query_as(PARTS).bind(tenant).bind(id).fetch_all(tx.conn()).await?;
        let mut parts = Vec::with_capacity(listed.len());
        let mut total: u64 = 0;
        for (n, name, kind, media_type, rows) in listed {
            let bytes: Vec<u8> = sqlx::query_scalar(PART_BYTES_OF)
                .bind(tenant)
                .bind(id)
                .bind(n)
                .fetch_one(tx.conn())
                .await?;
            let digest = sha256(&bytes);
            sqlx::query(SET_DIGEST)
                .bind(tenant)
                .bind(id)
                .bind(n)
                .bind(&digest)
                .execute(tx.conn())
                .await?;
            total += bytes.len() as u64;
            parts.push(json!({
                "n": n, "name": name, "kind": kind, "mediaType": media_type,
                "bytes": bytes.len(), "sha256": digest, "rows": rows,
            }));
        }
        let complete = cursor
            .contents
            .iter()
            .all(|c| c["rows"] == c["stored"] && c["hiddenFields"].as_array().is_none_or(Vec::is_empty));
        let manifest = json!({
            "formatVersion": 1,
            "offboarding": id,
            "tenant": tenant,
            "node": row.node,
            "startedAt": cursor.started_at.clone().unwrap_or_default(),
            "finishedAt": jiff::Timestamp::now().to_string(),
            "parts": parts,
            "contents": cursor.contents,
            "complete": complete,
            "blockers": found,
        });
        let bytes = core_vault::seal::jcs(&manifest)
            .ok_or("the manifest has no RFC 8785 form")?
            .into_bytes();
        if !self.within_cap(&mut tx, bytes.len()).await? {
            drop(tx);
            return Ok(Paged::Failed(codes::EXPORT_TOO_LARGE));
        }
        sqlx::query(NEW_PART)
            .bind(tenant)
            .bind(id)
            .bind(0_i32)
            .bind("manifest.json")
            .bind("manifest")
            .bind("application/json")
            .bind(&bytes)
            .bind(sha256(&bytes))
            .bind(0_i64)
            .execute(tx.conn())
            .await?;
        let moved: Option<Uuid> = sqlx::query_scalar(EXPORTED)
            .bind(tenant)
            .bind(id)
            .bind(json!(found))
            .fetch_optional(tx.conn())
            .await?;
        if moved.is_none() {
            return Ok(Paged::Stale);
        }
        let event = kn_audit::AuditEvent::builder(READY)
            .actor(kn_audit::Actor::system())
            .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
            .details(&OrgNodeExportReady {
                org_node: row.node,
                parts: parts.len() as u64,
                bytes: total,
                complete,
                blockers: found.len() as u64,
            })
            .build()?;
        let pending = vec![kn_audit::enqueue(self.audit()?, &mut tx, event).await?];
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(Paged::Done)
    }

    fn audit(&self) -> Result<&kn_audit::AuditQueue, BoxError> {
        self.records
            .engine()
            .pipeline()
            .emitter()
            .audit()
            .ok_or_else(|| "the export needs the audit queue".into())
    }

    /// R34 in `tx`: `EXPORT_FAILED` with `code`, the parts deleted, audited. Nothing when the row
    /// is no longer `EXPORTING`.
    async fn fail_in(&self, tx: &mut TenantTx<'_>, id: Uuid, code: &str) -> Result<Vec<PendingReceipt>, BoxError> {
        let tenant = tx.tenant().as_uuid();
        if Self::lock(tx, id)
            .await?
            .is_none_or(|row| row.status != status::EXPORTING)
        {
            return Ok(Vec::new());
        }
        sqlx::query(DELETE_PARTS)
            .bind(tenant)
            .bind(id)
            .execute(tx.conn())
            .await?;
        let node: Option<Uuid> = sqlx::query_scalar(FAIL)
            .bind(tenant)
            .bind(id)
            .bind(code)
            .fetch_optional(tx.conn())
            .await?;
        let Some(node) = node else {
            return Ok(Vec::new());
        };
        let event = kn_audit::AuditEvent::builder(FAILED)
            .actor(kn_audit::Actor::system())
            .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
            .details(&OrgNodeExportFailed {
                org_node: node,
                error_code: code.to_owned(),
            })
            .build()?;
        Ok(vec![kn_audit::enqueue(self.audit()?, tx, event).await?])
    }

    async fn fail(&self, job: &Job, id: Uuid, code: &str) -> Result<(), BoxError> {
        let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        let pending = self.fail_in(&mut tx, id, code).await?;
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(())
    }

    async fn attempt(&self, job: &Job) -> Result<(), BoxError> {
        let Some(id) = offboarding_of(job) else {
            let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        };
        let phase = self.row(&job.tenant, job.binding(), id).await?.and_then(|r| r.phase);
        let paged = if phase.as_deref() == Some(PHASE_PAGES) {
            self.page(job, id).await?
        } else {
            let _ = PHASE_QUIESCE;
            self.start(job, id).await?
        };
        match paged {
            Paged::Next | Paged::Done => Ok(()),
            Paged::Stale => {
                let mut tx = self.records.db().begin_tenant(&job.tenant, job.binding()).await?;
                job.complete(&mut tx).await?;
                tx.commit().await?;
                Ok(())
            }
            Paged::Failed(code) => self.fail(job, id, code).await,
        }
    }
}

impl Handler for Export {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "org-node export: a page failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = offboarding_of(job) else {
                return Ok(());
            };
            let code = match why {
                GiveUp::ContextEnded(_) => codes::ORG_CONTEXT_ENDED,
                GiveUp::TimedOut | GiveUp::Exhausted(_) | GiveUp::Abandoned => codes::EXPORT_ERROR,
            };
            // The audit is enqueued in the queue's own transaction: it commits with the give-up.
            if let Err(error) = self.fail_in(tx, id, code).await {
                tracing::warn!(job = %job.id, error = %error, "org-node export: recording the failure failed");
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_names_follow_r32() {
        assert_eq!(Content::Nodes.file(1), "nodes.ndjson.gz");
        assert_eq!(Content::Nodes.file(2), "nodes-2.ndjson.gz");
        assert_eq!(Content::Records("cases".into()).file(3), "records/cases/3.ndjson.gz");
        assert_eq!(Content::Records("cases".into()).part(), "records/cases");
        let plan = plan(&["a".into(), "b".into()]);
        assert_eq!(plan.first(), Some(&Content::Nodes));
        assert_eq!(plan.last(), Some(&Content::Documents));
        assert_eq!(plan.len(), 7);
    }

    #[test]
    fn gzip_members_concatenate() {
        use std::io::Read as _;
        let mut bytes = gzip(b"{\"a\":1}\n").unwrap();
        bytes.extend(gzip(b"{\"b\":2}\n").unwrap());
        let mut out = String::new();
        flate2::read::MultiGzDecoder::new(&bytes[..])
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "{\"a\":1}\n{\"b\":2}\n");
    }

    #[test]
    fn cursor_round_trips() {
        let cursor = Cursor {
            step: 2,
            after: Some(Uuid::nil()),
            hidden: ["secret".to_owned()].into(),
            ..Cursor::default()
        };
        let value = serde_json::to_value(&cursor).unwrap();
        assert_eq!(serde_json::from_value::<Cursor>(value).unwrap(), cursor);
    }

    #[test]
    fn sha256_is_lower_hex() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
