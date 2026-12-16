//! The `search reindex` background task (spec p2/32 §9.5, §9.7, §9.8). Every
//! `search.reindex.poll-seconds` it loops the tenants, one `TenantTx` at a time (rule 4), and:
//!
//! 1. retries failed records: a committed claim raises `attempts` and moves `next_attempt_at`
//!    first, then each claimed record runs the indexer in its own transaction, and a success
//!    deletes its row;
//! 2. runs one reindex job: claimed by lease, `search.reindex.batch-size` records per
//!    transaction by keyset on `id`, the cursor saved in the same transaction under the lease; a
//!    failed batch reruns one record per transaction, and a record that fails alone goes to
//!    `search_retry`. At the end of a collection, rows of gone records or no-longer-indexable
//!    fields are deleted and its coverage row is written. Nothing is emptied first (C14);
//! 3. runs one coverage walk: claimed by lease, by keyset, each batch under the collection's
//!    `FOR SHARE`. Missing and stale ids go to `search_retry`, orphan rows are deleted, and the
//!    counts are published only when the walk ends; the publishing transaction also checks once
//!    for `fulltext` rows of another configuration (kn-dev spec ops/db-query-load A3).
//!
//! Rows hold ids, counts and error classes only, never a value.

use std::sync::Arc;
use std::time::Duration;

use core_storage::TenantSource;
use core_storage::definition::{self, UserCollection};
use core_storage::search::indexable_fields;
use kn_db::{Db, DbError, TableTenancy, TenantScope, TenantTx};
use kn_settings::Settings;
use sea_query::{Alias, Expr, ExprTrait as _, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
use sqlx::{Postgres, QueryBuilder, Row as _};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::consumer::error_class;
use crate::indexer::{Column, Indexer, Outcome, Rows, columns, read_values, rows_of};
use crate::settings::{IndexSettings, text_config};

/// The background task's label.
pub const LABEL: &str = "search reindex";

/// The task.
#[derive(Clone)]
pub struct Jobs {
    db: Db,
    tenants: Arc<dyn TenantSource>,
    settings: Settings,
    indexer: Indexer,
}

impl std::fmt::Debug for Jobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jobs").finish_non_exhaustive()
    }
}

fn secs(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

/// A job as its claim reads it.
#[derive(Clone, Debug)]
struct Job {
    id: Uuid,
    collection: Option<Uuid>,
    generation: i32,
    pass_generation: i32,
    cursor_collection: Option<Uuid>,
    cursor_record: Option<Uuid>,
    lease: Uuid,
}

/// A coverage walk as its claim reads it.
#[derive(Clone, Debug)]
struct Walk {
    collection: Uuid,
    cursor: Option<Uuid>,
    lease: Uuid,
}

/// One batch's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Records with a token in an indexable column.
    pub indexable: i64,
    /// Of those, records with every expected row.
    pub indexed: i64,
    /// Records with an expected row missing.
    pub missing: i64,
    /// Records with a row older than the record.
    pub stale: i64,
    /// Rows of gone records or of fields that do not qualify, deleted.
    pub orphan: i64,
}

// --- failed records -----------------------------------------------------------------------

/// The claim: commits before the work, so a record that aborts its transaction cannot escape its
/// count. `$3` and `$4` are the base and maximum delays in seconds.
const CLAIM_RETRIES: &str = "UPDATE search_retry r SET attempts = r.attempts + 1, \
     next_attempt_at = now() + make_interval(secs => least($3 * power(2, r.attempts), $4)), updated_at = now() \
     FROM (SELECT id FROM search_retry WHERE tenant_id = $1 AND next_attempt_at <= now() AND attempts < $5 \
           ORDER BY collection_id, record_id LIMIT $2 FOR UPDATE SKIP LOCKED) due \
     WHERE r.tenant_id = $1 AND r.id = due.id RETURNING r.collection_id, r.record_id";

const DONE_RETRY: &str = "DELETE FROM search_retry WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3";

const CAPPED: &str = "SELECT count(*) FROM search_retry WHERE tenant_id = $1 AND attempts >= $2";

/// A record that failed: a new row due now, or the existing one due now again unless capped.
const FAILED: &str = "INSERT INTO search_retry (id, tenant_id, collection_id, record_id, error_class, attempts, \
     next_attempt_at, first_failed_at, updated_at) VALUES ($2, $1, $3, $4, $5, 0, now(), now(), now()) \
     ON CONFLICT (tenant_id, collection_id, record_id) DO UPDATE SET error_class = EXCLUDED.error_class, \
     next_attempt_at = now(), updated_at = now() WHERE search_retry.attempts < $6";

/// A reindex pass over a record clears its row, capped or not.
const PASSED: &str = "DELETE FROM search_retry WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)";

// --- reindex jobs -------------------------------------------------------------------------

const CLAIM_JOB: &str = "UPDATE search_reindex j SET state = 'RUNNING', lease_id = $2, \
     leased_until = now() + make_interval(secs => $3), pass_generation = coalesce(j.pass_generation, j.generation), \
     updated_at = now() \
     FROM (SELECT id FROM search_reindex WHERE tenant_id = $1 AND state IN ('PENDING', 'RUNNING') \
           AND (leased_until IS NULL OR leased_until < now()) ORDER BY created_at, id LIMIT 1 FOR UPDATE SKIP LOCKED) due \
     WHERE j.tenant_id = $1 AND j.id = due.id \
     RETURNING j.id, j.collection_id, j.generation, j.pass_generation, j.cursor_collection, j.cursor_record";

const SAVE_CURSOR: &str = "UPDATE search_reindex SET cursor_collection = $3, cursor_record = $4, \
     indexed = indexed + $5, leased_until = now() + make_interval(secs => $6), updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND lease_id = $7 AND state = 'RUNNING' RETURNING 1";

/// The pass's end: another pass when an enqueue raised the generation, else `DONE`.
const END_PASS: &str = "UPDATE search_reindex SET \
     state = CASE WHEN generation > pass_generation THEN 'RUNNING' ELSE 'DONE' END, \
     finished_at = CASE WHEN generation > pass_generation THEN NULL ELSE now() END, \
     lease_id = CASE WHEN generation > pass_generation THEN lease_id ELSE NULL END, \
     leased_until = CASE WHEN generation > pass_generation THEN leased_until ELSE NULL END, \
     cursor_collection = NULL, cursor_record = NULL, pass_generation = generation, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND lease_id = $3 AND state = 'RUNNING' RETURNING state";

const FAIL_ATTEMPT: &str = "UPDATE search_reindex SET attempts = attempts + 1, error_class = $4, \
     state = CASE WHEN attempts + 1 >= $5 THEN 'FAILED' ELSE state END, \
     finished_at = CASE WHEN attempts + 1 >= $5 THEN now() ELSE finished_at END, \
     lease_id = NULL, leased_until = NULL, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND lease_id = $3";

/// A pass's counts are newer than any walk claimed before it, so it also ends that walk: the walk's
/// save and publish check its lease and write nothing.
const PASS_COVERAGE: &str = "INSERT INTO search_coverage (id, tenant_id, collection_id, indexable, indexed, missing, \
     stale, orphan, checked_at, due_at, updated_at) \
     VALUES ($2, $1, $3, $4, $5, 0, 0, $6, now(), now() + make_interval(secs => $7), now()) \
     ON CONFLICT (tenant_id, collection_id) DO UPDATE SET indexable = EXCLUDED.indexable, \
     indexed = EXCLUDED.indexed, missing = 0, stale = 0, orphan = EXCLUDED.orphan, checked_at = now(), \
     due_at = EXCLUDED.due_at, cursor_record = NULL, walk_indexable = 0, walk_indexed = 0, walk_missing = 0, \
     walk_stale = 0, walk_orphan = 0, lease_id = NULL, leased_until = NULL, updated_at = now()";

const INDEXED_RECORDS: &str = "SELECT count(DISTINCT record_id) FROM kn_data.search_document \
     WHERE tenant_id = $1 AND collection_id = $2";

// --- coverage -----------------------------------------------------------------------------

const UNCOVERED: &str = "SELECT c.id FROM collection c WHERE c.tenant_id = $1 AND c.system_collection IS NOT TRUE \
     AND c.active IS NOT FALSE AND NOT EXISTS (SELECT 1 FROM search_coverage s \
     WHERE s.tenant_id = c.tenant_id AND s.collection_id = c.id) ORDER BY c.id";

const COVER: &str = "INSERT INTO search_coverage (id, tenant_id, collection_id, due_at, updated_at) \
     VALUES ($2, $1, $3, now(), now()) ON CONFLICT (tenant_id, collection_id) DO NOTHING";

const CLAIM_WALK: &str = "UPDATE search_coverage s SET lease_id = $2, leased_until = now() + make_interval(secs => $3), \
     updated_at = now() \
     FROM (SELECT id FROM search_coverage WHERE tenant_id = $1 AND due_at <= now() \
           AND (leased_until IS NULL OR leased_until < now()) ORDER BY due_at, id LIMIT 1 FOR UPDATE SKIP LOCKED) due \
     WHERE s.tenant_id = $1 AND s.id = due.id RETURNING s.collection_id, s.cursor_record";

const SAVE_WALK: &str = "UPDATE search_coverage SET cursor_record = $3, walk_indexable = walk_indexable + $4, \
     walk_indexed = walk_indexed + $5, walk_missing = walk_missing + $6, walk_stale = walk_stale + $7, \
     walk_orphan = walk_orphan + $8, leased_until = now() + make_interval(secs => $9), updated_at = now() \
     WHERE tenant_id = $1 AND collection_id = $2 AND lease_id = $10 RETURNING 1";

const PUBLISH_WALK: &str = "UPDATE search_coverage SET indexable = walk_indexable, indexed = walk_indexed, \
     missing = walk_missing, stale = walk_stale, orphan = walk_orphan, checked_at = now(), \
     due_at = now() + make_interval(secs => $3), cursor_record = NULL, walk_indexable = 0, walk_indexed = 0, \
     walk_missing = 0, walk_stale = 0, walk_orphan = 0, lease_id = NULL, leased_until = NULL, updated_at = now() \
     WHERE tenant_id = $1 AND collection_id = $2 AND lease_id = $4 \
     RETURNING missing, stale, orphan";

const DROP_WALK: &str = "DELETE FROM search_coverage WHERE tenant_id = $1 AND collection_id = $2";

const DOCUMENTS: &str = "SELECT record_id, field_id, config, updated_at::text FROM kn_data.search_document \
     WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)";

const DELETE_ROWS: &str = "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 \
     AND record_id = $3 AND field_id = ANY($4)";

/// Enqueues a reindex of a collection whose `fulltext` rows hold another configuration (§9.5).
/// Run once per walk, in the transaction that publishes it (kn-dev spec ops/db-query-load A3).
/// `config <> $4` is no index condition; the two ranges are, so with `ix_search_document_config`
/// each field is two descents that end at once when nothing differs (A1, A2).
pub const OTHER_CONFIG: &str = "SELECT EXISTS (SELECT 1 FROM kn_data.search_document WHERE tenant_id = $1 \
     AND collection_id = $2 AND field_id = ANY($3) AND (config < $4 OR config > $4))";

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant_predicate(TableTenancy::Tenant).value()
}

fn class_of(error: &DbError) -> &'static str {
    match error {
        DbError::Database(sqlx::Error::PoolTimedOut) => error_class::TIMEOUT,
        _ => error_class::DATABASE,
    }
}

/// The ids of `collection`'s index rows in `(after, upto]` (`upto` `None`: no end) whose record
/// is gone, and deletes them. Keyset batches of `limit` record ids.
async fn delete_gone(
    tx: &mut TenantTx<'_>,
    collection: &UserCollection,
    after: Option<Uuid>,
    upto: Option<Uuid>,
    keep: &[Uuid],
) -> Result<u64, DbError> {
    let tenant = tenant(tx);
    let table = tx.user_table(&collection.name)?.table_ref();
    let d = |c: &str| Expr::col((Alias::new("d"), Alias::new(c)));
    let mut live = Query::select();
    live.expr(Expr::val(1))
        .from(table.alias(Alias::new("t")))
        .and_where(Expr::col((Alias::new("t"), Alias::new("id"))).equals((Alias::new("d"), Alias::new("record_id"))));
    let mut delete = Query::delete();
    delete
        .from_table((Alias::new("kn_data"), Alias::new("search_document")))
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .and_where(Expr::col(Alias::new("collection_id")).eq(collection.id));
    if let Some(after) = after {
        delete.and_where(Expr::col(Alias::new("record_id")).gt(after));
    }
    if let Some(upto) = upto {
        delete.and_where(Expr::col(Alias::new("record_id")).lte(upto));
    }
    // A row is an orphan when its field does not qualify or its record is gone.
    let mut exists = Query::select();
    exists
        .expr(Expr::val(1))
        .from_as((Alias::new("kn_data"), Alias::new("search_document")), Alias::new("d"))
        .and_where(d("id").equals((Alias::new("search_document"), Alias::new("id"))))
        .and_where(
            Expr::exists(live).not().or(d("field_id")
                .eq(sea_query::extension::postgres::PgFunc::any(Expr::val(keep.to_vec())))
                .not()),
        );
    delete.and_where(Expr::exists(exists));
    let (text, values) = delete.build_sqlx(PostgresQueryBuilder);
    let done = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}

impl Jobs {
    /// The task on `db`.
    pub fn new(db: Db, tenants: Arc<dyn TenantSource>, settings: Settings, indexer: Indexer) -> Self {
        Self {
            db,
            tenants,
            settings,
            indexer,
        }
    }

    fn limits(&self) -> IndexSettings {
        IndexSettings::of(&self.settings.platform())
    }

    async fn config(&self, scope: &TenantScope) -> Result<String, DbError> {
        let view = self
            .settings
            .tenant(scope.id())
            .await
            .map_err(|e| DbError::Database(sqlx::Error::Protocol(format!("settings: {e}"))))?;
        Ok(text_config(&view))
    }

    /// Runs until `cancel`.
    pub async fn run(self, cancel: CancellationToken) {
        loop {
            let poll = self.limits().poll;
            self.poll(&cancel).await;
            tokio::select! {
                () = cancel.cancelled() => return,
                () = tokio::time::sleep(poll) => {}
            }
        }
    }

    /// One poll over every tenant. A tenant that fails is logged and the next one runs.
    pub async fn poll(&self, cancel: &CancellationToken) {
        let tenants = match self.tenants.all().await {
            Ok(tenants) => tenants,
            Err(error) => {
                tracing::warn!(%error, "search: the tenants could not be read");
                return;
            }
        };
        let mut capped = 0u64;
        for scope in tenants {
            if cancel.is_cancelled() {
                return;
            }
            match self.poll_tenant(&scope, cancel).await {
                Ok(count) => capped += count,
                Err(error) => {
                    tracing::warn!(tenant = %scope.id(), error_class = class_of(&error), "search: a tenant's poll failed");
                }
            }
        }
        self.indexer.metrics().failed_records.record(capped, &[]);
    }

    /// One tenant's poll; answers its capped failed records.
    pub async fn poll_tenant(&self, scope: &TenantScope, cancel: &CancellationToken) -> Result<u64, DbError> {
        let limits = self.limits();
        let config = self.config(scope).await?;
        self.retry(scope, &limits, &config).await?;
        self.reindex(scope, &limits, &config, cancel).await?;
        self.cover(scope, &limits, &config, cancel).await?;
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let capped: i64 = sqlx::query_scalar(CAPPED)
            .bind(tenant(&tx))
            .bind(limits.retry_max_attempts)
            .fetch_one(tx.conn())
            .await?;
        tx.rollback().await?;
        Ok(u64::try_from(capped).unwrap_or(0))
    }

    /// Step 1: failed records.
    pub async fn retry(&self, scope: &TenantScope, limits: &IndexSettings, config: &str) -> Result<(), DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let claimed: Vec<(Uuid, Uuid)> = sqlx::query_as(CLAIM_RETRIES)
            .bind(tenant(&tx))
            .bind(limits.batch_size)
            .bind(secs(limits.retry_base))
            .bind(secs(limits.retry_max_delay))
            .bind(limits.retry_max_attempts)
            .fetch_all(tx.conn())
            .await?;
        tx.commit().await?;
        for (collection, record) in claimed {
            let mut tx = self
                .db
                .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
                .await?;
            let indexed = self
                .indexer
                .index_by_id(&mut tx, collection, record, config, limits.max_field_bytes)
                .await;
            match indexed {
                Ok(_) => {
                    sqlx::query(DONE_RETRY)
                        .bind(tenant(&tx))
                        .bind(collection)
                        .bind(record)
                        .execute(tx.conn())
                        .await?;
                    tx.commit().await?;
                }
                Err(error) => {
                    tx.rollback().await?;
                    tracing::warn!(%collection, %record, error_class = class_of(&error), "search: a failed record failed again");
                }
            }
        }
        Ok(())
    }

    /// Records `(collection, record)` failed alone: a `search_retry` row due now.
    async fn failed(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        collection: Uuid,
        record: Uuid,
        class: &str,
    ) -> Result<(), DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        sqlx::query(FAILED)
            .bind(tenant(&tx))
            .bind(Uuid::now_v7())
            .bind(collection)
            .bind(record)
            .bind(class)
            .bind(limits.retry_max_attempts)
            .execute(tx.conn())
            .await?;
        tx.commit().await
    }

    /// Step 2: one reindex job, until its pass ends, its lease is lost or `cancel`.
    pub async fn reindex(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        config: &str,
        cancel: &CancellationToken,
    ) -> Result<(), DbError> {
        let lease = Uuid::now_v7();
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let row = sqlx::query(CLAIM_JOB)
            .bind(tenant(&tx))
            .bind(lease)
            .bind(secs(limits.lease))
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        let Some(row) = row else {
            return Ok(());
        };
        let mut job = Job {
            id: row.try_get(0)?,
            collection: row.try_get(1)?,
            generation: row.try_get(2)?,
            pass_generation: row.try_get::<Option<i32>, _>(3)?.unwrap_or(1),
            cursor_collection: row.try_get(4)?,
            cursor_record: row.try_get(5)?,
            lease,
        };
        tracing::debug!(job = %job.id, generation = job.generation, pass = job.pass_generation, "search: reindex job claimed");
        while !cancel.is_cancelled() {
            match self.step(scope, limits, config, &mut job).await {
                Ok(Step::Continue) => {}
                Ok(Step::Stop) => return Ok(()),
                Err(error) => {
                    let class = class_of(&error);
                    tracing::warn!(job = %job.id, error_class = class, "search: a reindex batch failed");
                    let mut tx = self
                        .db
                        .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
                        .await?;
                    sqlx::query(FAIL_ATTEMPT)
                        .bind(tenant(&tx))
                        .bind(job.id)
                        .bind(job.lease)
                        .bind(class)
                        .bind(limits.max_job_attempts)
                        .execute(tx.conn())
                        .await?;
                    tx.commit().await?;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// The collections a job walks after its cursor, in id order.
    async fn job_collections(&self, scope: &TenantScope, job: &Job) -> Result<Vec<Uuid>, DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let mut ids: Vec<Uuid> = match job.collection {
            Some(id) => vec![id],
            None => definition::load_all(&mut tx)
                .await?
                .into_iter()
                .filter(|c| c.active)
                .map(|c| c.id)
                .collect(),
        };
        tx.rollback().await?;
        ids.sort();
        if let Some(cursor) = job.cursor_collection {
            ids.retain(|id| *id >= cursor);
        }
        Ok(ids)
    }

    async fn step(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        config: &str,
        job: &mut Job,
    ) -> Result<Step, DbError> {
        let collections = self.job_collections(scope, job).await?;
        let Some(&current) = collections.first() else {
            return self.end_pass(scope, job).await;
        };
        if job.cursor_collection != Some(current) {
            job.cursor_collection = Some(current);
            job.cursor_record = None;
        }
        let next = collections.get(1).copied();
        let batch = u64::try_from(limits.batch_size).unwrap_or(500);
        // One batch in one transaction, the cursor saved with it under the lease.
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let Some(collection) = definition::load_one(&mut tx, current).await? else {
            tx.rollback().await?;
            return self.advance(scope, limits, job, next, 0).await;
        };
        let Some(collection) = definition::load_by_name(&mut tx, &collection.name, true).await? else {
            tx.rollback().await?;
            return self.advance(scope, limits, job, next, 0).await;
        };
        if !collection.active {
            tx.rollback().await?;
            return self.advance(scope, limits, job, next, 0).await;
        }
        let page = read_values(&mut tx, &collection.name, &[], Rows::After(job.cursor_record, batch)).await?;
        let ids: Vec<Uuid> = page.iter().map(|(id, _, _)| *id).collect();
        let done = self
            .index_batch(&mut tx, &collection, &ids, config, limits.max_field_bytes)
            .await;
        let indexed = match done {
            Ok(n) => {
                sqlx::query(PASSED)
                    .bind(tenant(&tx))
                    .bind(collection.id)
                    .bind(&ids)
                    .execute(tx.conn())
                    .await?;
                n
            }
            Err(_) => {
                // A SQL error aborted the batch: rerun it one record per transaction.
                tx.rollback().await?;
                tx = self
                    .db
                    .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
                    .await?;
                self.index_alone(scope, limits, &collection, &ids, config).await?
            }
        };
        let last = ids.last().copied();
        if ids.len() as u64 == batch {
            let saved: Option<i32> = sqlx::query_scalar(SAVE_CURSOR)
                .bind(tenant(&tx))
                .bind(job.id)
                .bind(collection.id)
                .bind(last)
                .bind(indexed)
                .bind(secs(limits.lease))
                .bind(job.lease)
                .fetch_optional(tx.conn())
                .await?;
            if saved.is_none() {
                tx.rollback().await?;
                return Ok(Step::Stop);
            }
            tx.commit().await?;
            job.cursor_record = last;
            return Ok(Step::Continue);
        }
        // The collection's end: orphans, then its coverage row.
        let keep: Vec<Uuid> = indexable_fields(&collection, &collection.catalog(self.indexer.catalog()))
            .into_iter()
            .map(|(f, _)| f.id)
            .collect();
        let orphans = delete_gone(&mut tx, &collection, None, None, &keep).await?;
        if orphans > 0 {
            self.indexer.metrics().purged.add(orphans, &[]);
        }
        let records: i64 = {
            let table = tx.user_table(&collection.name)?.table_ref();
            let mut count = Query::select();
            count
                .expr(Expr::col(Alias::new("id")).count())
                .from(table)
                .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant(&tx)));
            let (text, values) = count.build_sqlx(PostgresQueryBuilder);
            QueryBuilder::<Postgres>::with_arguments(text, values)
                .build()
                .fetch_one(tx.conn())
                .await?
                .try_get(0)?
        };
        let documents: i64 = sqlx::query_scalar(INDEXED_RECORDS)
            .bind(tenant(&tx))
            .bind(collection.id)
            .fetch_one(tx.conn())
            .await?;
        sqlx::query(PASS_COVERAGE)
            .bind(tenant(&tx))
            .bind(Uuid::now_v7())
            .bind(collection.id)
            .bind(records)
            .bind(documents)
            .bind(i64::try_from(orphans).unwrap_or(i64::MAX))
            .bind(secs(limits.coverage_interval))
            .execute(tx.conn())
            .await?;
        let saved: Option<i32> = sqlx::query_scalar(SAVE_CURSOR)
            .bind(tenant(&tx))
            .bind(job.id)
            .bind(next)
            .bind(Option::<Uuid>::None)
            .bind(indexed)
            .bind(secs(limits.lease))
            .bind(job.lease)
            .fetch_optional(tx.conn())
            .await?;
        if saved.is_none() {
            tx.rollback().await?;
            return Ok(Step::Stop);
        }
        tx.commit().await?;
        job.cursor_collection = next;
        job.cursor_record = None;
        if next.is_none() {
            return self.end_pass(scope, job).await;
        }
        Ok(Step::Continue)
    }

    /// Moves the job's cursor to `next` (a collection that is gone or inactive).
    async fn advance(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        job: &mut Job,
        next: Option<Uuid>,
        indexed: i64,
    ) -> Result<Step, DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let saved: Option<i32> = sqlx::query_scalar(SAVE_CURSOR)
            .bind(tenant(&tx))
            .bind(job.id)
            .bind(next)
            .bind(Option::<Uuid>::None)
            .bind(indexed)
            .bind(secs(limits.lease))
            .bind(job.lease)
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        if saved.is_none() {
            return Ok(Step::Stop);
        }
        job.cursor_collection = next;
        job.cursor_record = None;
        if next.is_none() {
            return self.end_pass(scope, job).await;
        }
        Ok(Step::Continue)
    }

    async fn end_pass(&self, scope: &TenantScope, job: &mut Job) -> Result<Step, DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let state: Option<String> = sqlx::query_scalar(END_PASS)
            .bind(tenant(&tx))
            .bind(job.id)
            .bind(job.lease)
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        match state.as_deref() {
            Some("RUNNING") => {
                // An enqueue during the pass: records already passed may have become indexable.
                job.cursor_collection = None;
                job.cursor_record = None;
                Ok(Step::Continue)
            }
            _ => Ok(Step::Stop),
        }
    }

    /// Indexes `ids` of `collection` (locked `FOR SHARE` in `tx`).
    async fn index_batch(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &UserCollection,
        ids: &[Uuid],
        config: &str,
        max_bytes: usize,
    ) -> Result<i64, DbError> {
        let mut indexed = 0;
        for id in ids {
            if let Outcome::Indexed(_) = self.indexer.index_in(tx, collection, *id, config, max_bytes).await? {
                indexed += 1;
            }
        }
        Ok(indexed)
    }

    /// A failed batch rerun one record per transaction; a record that fails alone goes to
    /// `search_retry`, so one bad record cannot stop a job.
    async fn index_alone(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        collection: &UserCollection,
        ids: &[Uuid],
        config: &str,
    ) -> Result<i64, DbError> {
        let mut indexed = 0;
        for id in ids {
            let mut tx = self
                .db
                .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
                .await?;
            match self
                .indexer
                .index(&mut tx, &collection.name, *id, config, limits.max_field_bytes)
                .await
            {
                Ok(outcome) => {
                    sqlx::query(PASSED)
                        .bind(tenant(&tx))
                        .bind(collection.id)
                        .bind([*id].as_slice())
                        .execute(tx.conn())
                        .await?;
                    tx.commit().await?;
                    if let Outcome::Indexed(_) = outcome {
                        indexed += 1;
                    }
                }
                Err(error) => {
                    tx.rollback().await?;
                    tracing::warn!(collection = %collection.id, record = %id, error_class = class_of(&error), "search: a record failed in a reindex");
                    self.failed(scope, limits, collection.id, *id, class_of(&error)).await?;
                }
            }
        }
        Ok(indexed)
    }

    /// Step 3: coverage rows for new collections, then one due walk.
    pub async fn cover(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        config: &str,
        cancel: &CancellationToken,
    ) -> Result<(), DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let uncovered: Vec<Uuid> = sqlx::query_scalar(UNCOVERED)
            .bind(tenant(&tx))
            .fetch_all(tx.conn())
            .await?;
        for collection in uncovered {
            sqlx::query(COVER)
                .bind(tenant(&tx))
                .bind(Uuid::now_v7())
                .bind(collection)
                .execute(tx.conn())
                .await?;
        }
        let lease = Uuid::now_v7();
        let row: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(CLAIM_WALK)
            .bind(tenant(&tx))
            .bind(lease)
            .bind(secs(limits.lease))
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        let Some((collection, cursor)) = row else {
            return Ok(());
        };
        let mut walk = Walk {
            collection,
            cursor,
            lease,
        };
        while !cancel.is_cancelled() {
            if !self.walk_batch(scope, limits, config, &mut walk).await? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// One batch of a walk; `false` when the walk ended or lost its lease.
    async fn walk_batch(
        &self,
        scope: &TenantScope,
        limits: &IndexSettings,
        config: &str,
        walk: &mut Walk,
    ) -> Result<bool, DbError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-search:jobs"))
            .await?;
        let found = match definition::load_one(&mut tx, walk.collection).await? {
            Some(found) => definition::load_by_name(&mut tx, &found.name, true).await?,
            None => None,
        };
        let Some(collection) = found.filter(|c| c.active) else {
            // Purged with its collection; nothing to check.
            sqlx::query(DROP_WALK)
                .bind(tenant(&tx))
                .bind(walk.collection)
                .execute(tx.conn())
                .await?;
            tx.commit().await?;
            return Ok(false);
        };
        let columns = columns(&collection, self.indexer.catalog());
        let batch = u64::try_from(limits.batch_size).unwrap_or(500);
        let page = read_values(&mut tx, &collection.name, &columns, Rows::After(walk.cursor, batch)).await?;
        let last = page.last().map(|(id, _, _)| *id);
        let ended = (page.len() as u64) < batch;
        let mut counts = self
            .check(
                &mut tx,
                &collection,
                &columns,
                &page,
                config,
                limits,
                walk.cursor,
                if ended { None } else { last },
            )
            .await?;
        let saved: Option<i32> = sqlx::query_scalar(SAVE_WALK)
            .bind(tenant(&tx))
            .bind(collection.id)
            .bind(last.or(walk.cursor))
            .bind(counts.indexable)
            .bind(counts.indexed)
            .bind(counts.missing)
            .bind(counts.stale)
            .bind(counts.orphan)
            .bind(secs(limits.lease))
            .bind(walk.lease)
            .fetch_optional(tx.conn())
            .await?;
        if saved.is_none() {
            tx.rollback().await?;
            return Ok(false);
        }
        if !ended {
            tx.commit().await?;
            walk.cursor = last;
            return Ok(true);
        }
        let published: Option<(Option<i64>, Option<i64>, Option<i64>)> = sqlx::query_as(PUBLISH_WALK)
            .bind(tenant(&tx))
            .bind(collection.id)
            .bind(secs(limits.coverage_interval))
            .bind(walk.lease)
            .fetch_optional(tx.conn())
            .await?;
        if published.is_some() {
            // A fulltext row of another configuration: a reindex, not per-record repair (§9.5);
            // once per walk, with its publish (kn-dev spec ops/db-query-load A3).
            let fulltext: Vec<Uuid> = columns
                .iter()
                .filter(|c| c.shape.mode == core_model::search::Mode::Fulltext)
                .map(|c| c.field)
                .collect();
            let other: bool = sqlx::query_scalar(OTHER_CONFIG)
                .bind(tenant(&tx))
                .bind(collection.id)
                .bind(&fulltext)
                .bind(config)
                .fetch_one(tx.conn())
                .await?;
            if other {
                core_storage::search::enqueue(&mut tx, Some(collection.id), None).await?;
            }
        }
        tx.commit().await?;
        if let Some((missing, stale, orphan)) = published {
            let metrics = self.indexer.metrics();
            let count = |n: Option<i64>| u64::try_from(n.unwrap_or(0)).unwrap_or(0);
            metrics.coverage("missing", count(missing));
            metrics.coverage("stale", count(stale));
            metrics.coverage("orphan", count(orphan));
            counts = Counts {
                missing: missing.unwrap_or(0),
                stale: stale.unwrap_or(0),
                orphan: orphan.unwrap_or(0),
                ..counts
            };
            if counts.missing + counts.stale + counts.orphan > 0 {
                tracing::warn!(
                    collection = %collection.id,
                    missing = counts.missing,
                    stale = counts.stale,
                    orphan = counts.orphan,
                    "search: coverage found index gaps; missing and stale records are queued for retry"
                );
            }
        }
        Ok(false)
    }

    /// Checks one page of records in `(after, upto]` (`upto` `None`: the walk's open last range)
    /// against their index rows: queues missing and stale ids, deletes orphan rows.
    #[allow(clippy::too_many_arguments)]
    async fn check(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &UserCollection,
        columns: &[Column],
        page: &[crate::indexer::Values],
        config: &str,
        limits: &IndexSettings,
        after: Option<Uuid>,
        upto: Option<Uuid>,
    ) -> Result<Counts, DbError> {
        let tenant = tenant(tx);
        let ids: Vec<Uuid> = page.iter().map(|(id, _, _)| *id).collect();
        let rows = sqlx::query(DOCUMENTS)
            .bind(tenant)
            .bind(collection.id)
            .bind(&ids)
            .fetch_all(tx.conn())
            .await?;
        let mut documents: std::collections::HashMap<Uuid, Vec<(Uuid, String, jiff::Timestamp)>> = Default::default();
        for row in &rows {
            let updated: String = row.try_get(3)?;
            let updated = crate::indexer::parse_timestamp(&updated)
                .map_err(|e| DbError::Database(sqlx::Error::Decode(e.into())))?;
            documents
                .entry(row.try_get(0)?)
                .or_default()
                .push((row.try_get(1)?, row.try_get(2)?, updated));
        }
        let grace = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::try_from(limits.coverage_grace).unwrap_or_default())
            .unwrap_or(jiff::Timestamp::MIN);
        let mut counts = Counts::default();
        let mut repair: Vec<Uuid> = Vec::new();
        let mut pins = std::collections::HashMap::new();
        for (id, values, updated) in page {
            // R33: a defined value's text is its pinned set's searchable keys'.
            let mut values = values.clone();
            crate::indexer::defined_text(tx, columns, &mut values, &mut pins).await?;
            let (expected, _) = rows_of(columns, &values, config, limits.max_field_bytes);
            let held = documents.remove(id).unwrap_or_default();
            // Orphans: rows of fields that hold no token now, or do not qualify.
            let orphan: Vec<Uuid> = held
                .iter()
                .filter(|(field, _, _)| !expected.iter().any(|row| row.field == *field))
                .map(|(field, _, _)| *field)
                .collect();
            if !orphan.is_empty() {
                let gone = sqlx::query(DELETE_ROWS)
                    .bind(tenant)
                    .bind(collection.id)
                    .bind(id)
                    .bind(&orphan)
                    .execute(tx.conn())
                    .await?
                    .rows_affected();
                counts.orphan += i64::try_from(gone).unwrap_or(0);
            }
            // Records written within the grace period are lag, not a gap.
            if *updated > grace || expected.is_empty() {
                continue;
            }
            counts.indexable += 1;
            let missing = expected
                .iter()
                .any(|row| !held.iter().any(|(field, _, _)| *field == row.field));
            let stale = held.iter().any(|(_, _, at)| at < updated);
            if missing {
                counts.missing += 1;
            } else if stale {
                counts.stale += 1;
            } else {
                counts.indexed += 1;
            }
            if missing || stale {
                repair.push(*id);
            }
        }
        // Rows of records that no longer exist in this range, or past the last record.
        let keep: Vec<Uuid> = columns.iter().map(|c| c.field).collect();
        let gone = delete_gone(tx, collection, after, upto, &keep).await?;
        counts.orphan += i64::try_from(gone).unwrap_or(0);
        if counts.orphan > 0 {
            self.indexer
                .metrics()
                .purged
                .add(u64::try_from(counts.orphan).unwrap_or(0), &[]);
        }
        for record in repair {
            sqlx::query(FAILED)
                .bind(tenant)
                .bind(Uuid::now_v7())
                .bind(collection.id)
                .bind(record)
                .bind(error_class::COVERAGE)
                .bind(limits.retry_max_attempts)
                .execute(tx.conn())
                .await?;
        }
        Ok(counts)
    }
}

enum Step {
    Continue,
    Stop,
}
