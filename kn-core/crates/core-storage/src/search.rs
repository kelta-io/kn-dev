//! The search index's definition side (spec p2/32 §9.1, §9.5): which fields of a user collection
//! are indexable, by `core_model::search::indexable`, and the writes a definition change makes to
//! the index in its own transaction (purge and enqueue). Rows are ids, field ids and lexemes only.
//! The index itself is kn-core's `core-search`; these live here so the definition hooks of
//! `core-metadata` reach them without a dependency on the search service.

use core_catalogs::FieldTypeCatalog;
use core_model::Classification;
use core_model::search::{FieldFacts, Mode, indexable};
use kn_db::{DbError, TableTenancy, TenantTx};
use uuid::Uuid;

use crate::definition::{UserCollection, UserField};

/// The facts of `field` of `collection`, its type resolved in `catalog` (the base catalog with
/// the tenant's own entries). `None` when the type is unknown.
pub fn facts(collection: &UserCollection, field: &UserField, catalog: &FieldTypeCatalog) -> Option<FieldFacts> {
    let entry = catalog.get(&field.type_key)?;
    let a = &field.attributes;
    Some(FieldFacts::of_entry(
        entry,
        collection.active && field.active && !field.is_audit(),
        a.searchable,
        collection.display_field.as_deref() == Some(field.name.as_str()),
        // Spec p2/21 R10: a tenant field is server-only exactly when it is `secret`.
        a.classification == Some(Classification::Secret),
        a.encrypted,
        a.classification,
    ))
}

/// The indexable fields of `collection` and how each is indexed, in field order.
pub fn indexable_fields<'c>(collection: &'c UserCollection, catalog: &FieldTypeCatalog) -> Vec<(&'c UserField, Mode)> {
    collection
        .fields
        .iter()
        .filter_map(|field| Some((field, indexable(&facts(collection, field, catalog)?)?)))
        .collect()
}

const PURGE_FIELDS: &str =
    "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 AND field_id = ANY($3)";

const PURGE_EXCEPT: &str =
    "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 AND NOT (field_id = ANY($3))";

const PURGE_DOCUMENTS: &str = "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2";
const PURGE_RETRIES: &str = "DELETE FROM search_retry WHERE tenant_id = $1 AND collection_id = $2";
const PURGE_COVERAGE: &str = "DELETE FROM search_coverage WHERE tenant_id = $1 AND collection_id = $2";
const PURGE_JOBS: &str =
    "DELETE FROM search_reindex WHERE tenant_id = $1 AND collection_id = $2 AND state IN ('PENDING', 'RUNNING')";

/// One active job per (tenant, collection); a second enqueue adds one to its generation, so a
/// running pass that already passed records runs again (§9.7).
const ENQUEUE: &str = "INSERT INTO search_reindex (id, tenant_id, collection_id, state, created_by, updated_at) \
     VALUES ($2, $1, $3, 'PENDING', $4, now()) \
     ON CONFLICT (tenant_id, collection_id) WHERE state IN ('PENDING', 'RUNNING') \
     DO UPDATE SET generation = search_reindex.generation + 1, updated_at = now() RETURNING id";

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant_predicate(TableTenancy::Tenant).value()
}

/// Deletes the index rows of `fields` of collection `collection`: they stopped being
/// indexable (§9.5). Answers how many went.
pub async fn purge_fields(tx: &mut TenantTx<'_>, collection: Uuid, fields: &[Uuid]) -> Result<u64, DbError> {
    if fields.is_empty() {
        return Ok(0);
    }
    let tenant = tenant(tx);
    let done = sqlx::query(PURGE_FIELDS)
        .bind(tenant)
        .bind(collection)
        .bind(fields)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}

/// Deletes the index rows of every field of `collection` outside `keep`, the fields indexable
/// now. A definition change runs it with the definition it just wrote, so whatever stopped
/// being indexable goes in the same transaction (§9.5, R11).
pub async fn purge_except(tx: &mut TenantTx<'_>, collection: Uuid, keep: &[Uuid]) -> Result<u64, DbError> {
    let tenant = tenant(tx);
    let done = sqlx::query(PURGE_EXCEPT)
        .bind(tenant)
        .bind(collection)
        .bind(keep)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}

/// A collection deleted or deactivated: its index rows, failed records, coverage row and active
/// jobs go (§9.5).
pub async fn purge_collection(tx: &mut TenantTx<'_>, collection: Uuid) -> Result<u64, DbError> {
    let tenant = tenant(tx);
    let mut gone = 0;
    for statement in [PURGE_DOCUMENTS, PURGE_RETRIES, PURGE_COVERAGE, PURGE_JOBS] {
        let done = sqlx::query(statement)
            .bind(tenant)
            .bind(collection)
            .execute(tx.conn())
            .await?;
        if statement == PURGE_DOCUMENTS {
            gone = done.rows_affected();
        }
    }
    Ok(gone)
}

/// Enqueues a reindex of `collection` (`None`: every user collection) in `tx`: a new job, or one
/// more generation of the active one. Answers the job.
pub async fn enqueue(
    tx: &mut TenantTx<'_>,
    collection: Option<Uuid>,
    created_by: Option<Uuid>,
) -> Result<Uuid, DbError> {
    let tenant = tenant(tx);
    let id: Uuid = sqlx::query_scalar(ENQUEUE)
        .bind(tenant)
        .bind(Uuid::now_v7())
        .bind(collection)
        .bind(created_by)
        .fetch_one(tx.conn())
        .await?;
    Ok(id)
}

/// Whether the tenant needs its first reindex: it has a user collection, no job has finished and
/// no all-collections job is active.
const NEEDS_FIRST: &str = "SELECT EXISTS (SELECT 1 FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE) \
     AND NOT EXISTS (SELECT 1 FROM search_reindex WHERE tenant_id = $1 \
     AND (state = 'DONE' OR (collection_id IS NULL AND state IN ('PENDING', 'RUNNING'))))";

/// `migrate`'s `enqueue-search-reindex` for the transaction's tenant (spec p2/32 §9.7): a job over
/// every user collection when it has some and none has run, because the consumer's new durable
/// starts at "new" and existing records have no event. Answers the job, if one was added.
pub async fn enqueue_first(tx: &mut TenantTx<'_>) -> Result<Option<Uuid>, DbError> {
    let needed: bool = sqlx::query_scalar(NEEDS_FIRST)
        .bind(tenant(tx))
        .fetch_one(tx.conn())
        .await?;
    if !needed {
        return Ok(None);
    }
    enqueue(tx, None, None).await.map(Some)
}
