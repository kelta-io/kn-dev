//! User collection definitions (spec p1/07): the rules and effects of the `collections` and
//! `fields` kernel collections for the collections a tenant defines, bound in `main()` by
//! [`bind`]. System definition rows are the packages' (spec p1/03 C23): every hook here passes a
//! row whose collection is a system collection.
//!
//! - [`crate::collections`]: name rules, platform-set values, the table, the audit fields, the
//!   definition version, and the delete guard (references, records) and effect (the table).
//! - [`crate::fields`]: name and type rules, the stored column, derived reference attributes,
//!   reference targets, clashes, the column and its indexes, and the delete guard and effect.
//! - [`crate::define`]: `POST /api/collections/_define`, all or nothing.
//! - [`crate::collection_schema`]: `GET /api/collections/{name}/schema`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_storage::{StorageError, engine};
use futures::future::BoxFuture;
use kn_config::Live;
use kn_db::TenantTx;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::actor::Actor;
use crate::error::{FieldError, VALIDATION_FAILED, WriteError};
use crate::hooks::{Access, AccessHook, HookContext, HooksBuilder, PreLockHook, PreLocked, StoredRead};
use crate::store::{self, Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "user-definitions";

/// The writer of the rows a definition write implies: a new collection's audit fields and a
/// deleted collection's fields. A platform writer: these rows are the platform's template, not
/// the caller's (spec p1/07 C16).
pub const DEFINITIONS: Actor = Actor::Platform(crate::PlatformWriter::DEFINITIONS);

/// `503` `SCHEMA_BUSY` (DDL engine contract).
pub const SCHEMA_BUSY: &str = "SCHEMA_BUSY";
/// `400` `TOO_MANY_COLUMNS` (Q16).
pub const TOO_MANY_COLUMNS: &str = "TOO_MANY_COLUMNS";
/// `400` `COLUMN_NAME_CONFLICT` (C7).
pub const COLUMN_NAME_CONFLICT: &str = "COLUMN_NAME_CONFLICT";
/// `400` `RESERVED_COLLECTION_NAME` (R6).
pub const RESERVED_COLLECTION_NAME: &str = "RESERVED_COLLECTION_NAME";

/// What the definition hooks read.
#[derive(Clone, Debug)]
pub struct Config {
    /// `metadata.ddl.lock-timeout-ms`, read at every DDL session.
    pub lock_timeout: Live<Duration>,
    /// The settings, for `metadata.range-keys.max-per-collection` (kn-dev spec p2/48 R2).
    pub settings: kn_settings::Settings,
    /// The first path segments of the core's non-collection `/api/` routes (C14).
    pub reserved_segments: BTreeSet<String>,
}

/// Name of the stage 1a hook that takes the tenant's DDL lock first ([`DdlLockFirst`]).
pub const DDL_LOCK_FIRST: &str = "ddl-lock-first";

/// Stage 1a of every `collections` and `fields` write in a tenant transaction (spec p1/07 §9):
/// takes the tenant's DDL lock before the write stores anything
/// ([`core_storage::engine::lock`]). A write that stored a row first (its own, a history row,
/// an outbox row) holds `ROW SHARE` on `public.tenant` while it waits for the lock, and a running
/// `DROP TABLE` waits for that.
///
/// The lock order of a tenant's definition writes is: the `collections` row, then the DDL lock,
/// then the rows written (spec p2/32 §9.5). A field create locks its parent `FOR NO KEY UPDATE`
/// here; a field update or delete locks it in [`CollectionFirst`], before its own row; a
/// collection write locks its own row first. A validation rule create locks its parent `FOR KEY
/// SHARE`. A write without DDL waits for the tenant's running DDL too, bounded by
/// `metadata.ddl.lock-timeout-ms`.
#[derive(Debug)]
pub struct DdlLockFirst {
    config: Arc<Config>,
}

impl AccessHook for DdlLockFirst {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(());
            }
            if matches!(access, Access::Create)
                && context.collection.name() == FIELDS
                && let Some(parent) = body.and_then(|b| uuid(b, "collectionId"))
                && let Tx::Tenant(tenant) = tx
            {
                // Spec p2/32 §9.5: the collection row first, `NO KEY`, bounded.
                lock_collection(tenant, self.config.lock_timeout.get(), parent).await?;
            } else if matches!(access, Access::Create)
                && matches!(
                    context.collection.name(),
                    core_model::VALIDATION_RULES | core_model::SEAL_RULES
                )
                && let Some(parent) = body.and_then(|b| uuid(b, "collectionId"))
            {
                let collections = context
                    .registry
                    .get(COLLECTIONS)
                    .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
                store::lock_key(tx, collections, parent).await?;
            }
            let Tx::Tenant(tenant) = tx else {
                return Ok(());
            };
            engine::lock(tenant, self.config.lock_timeout.get())
                .await
                .map_err(|e| storage_error(e, "", None))
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Takes locks: a missing parent changes nothing, and no stored value answers the caller.
        Vec::new()
    }
}

/// Locks the `collection` row of a definition write `FOR NO KEY UPDATE` (spec p2/32 §9.5), with
/// its wait bounded by `metadata.ddl.lock-timeout-ms`: it conflicts with a search indexer's
/// `FOR SHARE`, so no indexer writes under a definition change, and a foreign key check on
/// `collection` does not wait for it. Past the timeout the write answers `503 DATABASE_BUSY`.
pub(crate) async fn lock_collection(tx: &mut TenantTx<'_>, timeout: Duration, id: Uuid) -> Result<bool, WriteError> {
    const LOCK: &str = "SELECT 1 FROM collection WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE";
    Ok(tx.lock_row_within(timeout, LOCK, id).await?)
}

/// Stage 0 of a `fields` update or delete (spec p2/32 §9.5): reads the field's `collectionId`
/// without a lock, locks that collection, and has the pipeline check the field still names it
/// once the field row is locked. Every definition write then locks the collection first, so a
/// field write cannot cycle with a collection delete or an indexer.
#[derive(Debug)]
pub struct CollectionFirst {
    config: Arc<Config>,
}

/// Name of [`CollectionFirst`].
pub const COLLECTION_FIRST: &str = "collection-first";

const FIELD_COLLECTION: &str = "SELECT collection_id FROM field WHERE tenant_id = $1 AND id = $2";

impl PreLockHook for CollectionFirst {
    fn lock<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        Box::pin(async move {
            let Tx::Tenant(tenant) = tx else {
                return Ok(None);
            };
            let predicate = tenant.tenant_predicate(kn_db::TableTenancy::Tenant).value();
            let parent: Option<Uuid> = sqlx::query_scalar(FIELD_COLLECTION)
                .bind(predicate)
                .bind(id)
                .fetch_optional(tenant.conn())
                .await
                .map_err(|e| WriteError::Db(e.into()))?;
            let Some(parent) = parent else {
                return Ok(None);
            };
            lock_collection(tenant, self.config.lock_timeout.get(), parent).await?;
            Ok(Some(PreLocked {
                attribute: "collectionId",
                value: Value::String(parent.to_string()),
            }))
        })
    }
}

/// Binds the collection and field hooks (after spec p1/03's system-definition guard, so a
/// system row is refused before these run).
pub fn bind(builder: HooksBuilder, config: Config) -> HooksBuilder {
    let config = Arc::new(config);
    let first = Arc::new(DdlLockFirst { config: config.clone() });
    let collection_first = Arc::new(CollectionFirst { config: config.clone() });
    let field_type_search = Arc::new(crate::search_index::FieldTypeSearch {
        lock_timeout: config.lock_timeout.clone(),
    });
    let collections = Arc::new(crate::collections::CollectionRules::new(config.clone()));
    let fields = Arc::new(crate::fields::FieldRules::new(config));
    crate::field_types::FieldTypeRules::bind(crate::writable_by::bind(crate::owner_rules::bind(
        crate::picklists::bind(builder),
    )))
    .pre_lock(FIELDS, COLLECTION_FIRST, collection_first)
    .effect(
        core_model::kernel::FIELD_TYPES,
        crate::search_index::FIELD_TYPE_SEARCH,
        field_type_search,
    )
    .access(COLLECTIONS, DDL_LOCK_FIRST, first.clone())
    .access(FIELDS, DDL_LOCK_FIRST, first.clone())
    .access("global-picklists", DDL_LOCK_FIRST, first.clone())
    // Spec p2/26: a rule's save reads the definition, and the limit counts under this lock.
    .access(core_model::VALIDATION_RULES, DDL_LOCK_FIRST, first.clone())
    // Kn-dev spec p2/47: a seal rule's save reads the definition and counts under this lock too.
    .access(core_model::SEAL_RULES, DDL_LOCK_FIRST, first)
    .normalize(COLLECTIONS, NAME, collections.clone())
    .validator(COLLECTIONS, NAME, collections.clone())
    .effect(COLLECTIONS, NAME, collections.clone())
    .delete_guard(COLLECTIONS, NAME, collections.clone())
    .delete_effect(COLLECTIONS, NAME, collections)
    .normalize(FIELDS, NAME, fields.clone())
    .defaults(FIELDS, NAME, fields.clone())
    .validator(FIELDS, NAME, fields.clone())
    .effect(FIELDS, NAME, fields.clone())
    .delete_guard(FIELDS, NAME, fields.clone())
    .delete_effect(FIELDS, NAME, fields.clone())
    .ownership(FIELDS, NAME, fields)
}

/// The string value of `name`.
pub(crate) fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// The UUID value of `name`.
pub(crate) fn uuid(record: &Record, name: &str) -> Option<Uuid> {
    text(record, name).and_then(|s| Uuid::parse_str(s).ok())
}

/// The boolean value of `name`, `false` when absent.
pub(crate) fn flag(record: &Record, name: &str) -> bool {
    record.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// A `collections` row a tenant defined (`systemCollection` not true).
pub(crate) fn is_user_collection(record: &Record) -> bool {
    !flag(record, "systemCollection")
}

/// A `VALIDATION_FAILED` error on `field`.
pub(crate) fn invalid(field: &str, message: impl Into<String>) -> FieldError {
    FieldError::new(field, VALIDATION_FAILED, message)
}

/// The tenant transaction of a user definition write.
pub(crate) fn tenant_tx<'b, 'db>(tx: &'b mut Tx<'_, 'db>) -> Result<&'b mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(tx) => Ok(tx),
        _ => Err(WriteError::Internal(
            "a user collection definition is written in a tenant transaction".into(),
        )),
    }
}

/// The `collections` row `id`, if any.
pub(crate) async fn collection_row(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<Record>, WriteError> {
    let collections = context
        .registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    store::find(tx, collections, id, false).await
}

/// The answer of a DDL failure on collection `collection` (DDL engine contract).
pub(crate) fn storage_error(error: StorageError, collection: &str, field: Option<&str>) -> WriteError {
    match error {
        StorageError::Busy => WriteError::Unavailable {
            code: SCHEMA_BUSY,
            detail: "The collection's table is busy; retry the change".into(),
            retry_after_secs: 1,
        },
        StorageError::TooManyColumns => WriteError::Validation(vec![FieldError {
            field: None,
            code: Some(TOO_MANY_COLUMNS.into()),
            message: format!(
                "Collection '{collection}' has reached PostgreSQL's column limit; dropped fields count until the \
                 table is rewritten"
            ),
            meta: Map::new(),
        }]),
        StorageError::Duplicate { .. } => WriteError::field(FieldError::new(
            "uniqueConstraint",
            "unique",
            format!(
                "Field '{}' has duplicate values; remove them before making it unique",
                field.unwrap_or_default()
            ),
        )),
        StorageError::DuplicateKey { columns } => WriteError::field(FieldError::new(
            "uniqueConstraints",
            "unique",
            format!(
                "Columns {} have duplicate values; remove them before making them unique",
                columns.join(", ")
            ),
        )),
        StorageError::Overlap { .. } => WriteError::field(FieldError::new(
            "rangeKeys",
            crate::range_keys::OVERLAP,
            "Rows already overlap; fix them before adding the key",
        )),
        StorageError::NotATarget(target) => WriteError::field(invalid(
            "referenceTarget",
            format!("Collection '{target}' cannot be a reference target"),
        )),
        StorageError::OffRoot => crate::tree_scope::in_use(collection, None),
        StorageError::Db(e) => WriteError::Db(e),
    }
}
