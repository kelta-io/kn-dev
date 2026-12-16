//! One record's index rows (spec p2/32 §9.5 steps 2 to 4). The indexer reads no value from an
//! event: it re-reads the record under the collection's `FOR SHARE`, so no definition change
//! commits under it, and under a per-record advisory lock, so a record's two events serialize and
//! the later one reads the latest commit. Order does not matter, and a slim event needs no second
//! path (R13). Only indexable columns are read into the process (§9.1).

use std::sync::Arc;

use core_catalogs::FieldTypeCatalog;
use core_model::search::Mode;
use core_storage::definition::{self, UserCollection};
use core_storage::search::indexable_fields;
use kn_db::{DbError, TableTenancy, TenantTx};
use sea_query::{Alias, Expr, ExprTrait as _, Func, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

use crate::backend::{FieldRow, PgBackend, SearchBackend};
use crate::metrics::Metrics;
use crate::tokenize::{Shape, index_text};

/// The text configuration of an `exact` row.
pub const SIMPLE: &str = "simple";

/// What [`Indexer::index`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No user collection by that name, or an inactive one: nothing to index.
    Skipped,
    /// The record is gone: its rows were removed.
    Removed,
    /// The record's rows now hold its indexable values: this many.
    Indexed(usize),
}

/// One indexable column of a collection, as the indexer reads it.
#[derive(Clone, Debug)]
pub struct Column {
    /// The field.
    pub field: Uuid,
    /// Its column.
    pub column: String,
    /// How it is read and indexed.
    pub shape: Shape,
    /// A `DEFINED_VALUES` column: its text is its pinned set's searchable keys' (R33), found per
    /// record by [`defined_text`].
    pub defined: bool,
}

/// The indexable columns of `collection`, its types resolved in `base` and its own entries.
pub fn columns(collection: &UserCollection, base: &FieldTypeCatalog) -> Vec<Column> {
    let catalog = collection.catalog(base);
    indexable_fields(collection, &catalog)
        .into_iter()
        .map(|(field, mode)| Column {
            field: field.id,
            column: field.column.clone(),
            shape: Shape {
                mode,
                codec: catalog.get(&field.type_key).and_then(|entry| entry.codec),
            },
            defined: catalog
                .get(&field.type_key)
                .is_some_and(|entry| entry.is_defined_values()),
        })
        .collect()
}

/// The record's lock key: both events of one record serialize on it.
pub fn record_key(collection: Uuid, record: Uuid) -> i64 {
    let c = collection.as_u64_pair();
    let r = record.as_u64_pair();
    i64::from_ne_bytes((c.0 ^ c.1 ^ r.0.rotate_left(17) ^ r.1).to_ne_bytes())
}

/// Which rows [`read_values`] reads.
#[derive(Clone, Copy, Debug)]
pub enum Rows<'a> {
    /// These ids.
    Ids(&'a [Uuid]),
    /// Keyset: up to `limit` rows with an id above `after`, in id order.
    After(Option<Uuid>, u64),
}

/// One record as the index sees it: its id, its values of the indexable columns (JSON, in
/// column order) and its `updated_at`.
pub type Values = (Uuid, Vec<Option<Value>>, jiff::Timestamp);

/// The `rows` of `table` with their values of `columns`, in id order. Only indexable columns are
/// read into the process (§9.1).
pub async fn read_values(
    tx: &mut TenantTx<'_>,
    table: &str,
    columns: &[Column],
    rows: Rows<'_>,
) -> Result<Vec<Values>, DbError> {
    let tenant = tx.tenant_predicate(TableTenancy::Tenant).value();
    let table = tx.user_table(table)?.table_ref();
    let t = |column: &str| Expr::col((Alias::new("t"), Alias::new(column)));
    let mut select = Query::select();
    select
        .expr(t("id"))
        .expr(Func::cast_as(t("updated_at"), Alias::new("text")))
        .from(table.alias(Alias::new("t")))
        .and_where(t("tenant_id").eq(tenant))
        .order_by((Alias::new("t"), Alias::new("id")), sea_query::Order::Asc);
    match rows {
        Rows::Ids(ids) => {
            select.and_where(t("id").is_in(ids.iter().copied()));
        }
        Rows::After(after, limit) => {
            if let Some(after) = after {
                select.and_where(t("id").gt(after));
            }
            select.limit(limit);
        }
    }
    for column in columns {
        select.expr(Func::cast_as(
            Func::cust(Alias::new("to_jsonb")).arg(t(&column.column)),
            Alias::new("text"),
        ));
    }
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .fetch_all(tx.conn())
        .await?;
    let decode = |e: String| DbError::Database(sqlx::Error::Decode(e.into()));
    rows.iter()
        .map(|row| {
            let id: Uuid = row.try_get(0)?;
            let updated: String = row.try_get(1)?;
            let updated = parse_timestamp(&updated).map_err(decode)?;
            let values = (0..columns.len())
                .map(|i| {
                    row.try_get::<Option<String>, _>(i + 2)?
                        .map(|text| serde_json::from_str(&text).map_err(|e| decode(e.to_string())))
                        .transpose()
                })
                .collect::<Result<Vec<_>, DbError>>()?;
            Ok((id, values, updated))
        })
        .collect()
}

/// Replaces each `DEFINED_VALUES` value of `values` (`{set, values}`) with the text of its pinned
/// set's searchable keys (kn-dev spec p10/11 R33), so [`rows_of`] indexes it as any text. The set
/// is the record's own pin, so a retired or newer set changes nothing about it; a value with no
/// pin, an unreadable set or no searchable key is not indexed. The index is built as the
/// platform: each hit is filtered by the caller's read before it is served (R25).
pub async fn defined_text(
    tx: &mut TenantTx<'_>,
    columns: &[Column],
    values: &mut [Option<Value>],
    items: &mut std::collections::HashMap<Uuid, Vec<core_metadata::defined::Item>>,
) -> Result<(), DbError> {
    for (column, value) in columns.iter().zip(values.iter_mut()) {
        if !column.defined {
            continue;
        }
        let Some(stored) = value.take() else { continue };
        let Some((Some(set), values)) = core_metadata::defined::split(&stored) else {
            continue;
        };
        let Ok(set) = Uuid::parse_str(set) else { continue };
        let loaded = match items.remove(&set) {
            Some(loaded) => loaded,
            None => core_metadata::defined_write::load_items(&mut core_metadata::store::Tx::Tenant(tx), set)
                .await
                .map_err(|e| DbError::Database(sqlx::Error::Protocol(e.to_string())))?,
        };
        let text = core_metadata::defined::search_text(&loaded, values);
        items.insert(set, loaded);
        if !text.is_empty() {
            *value = Some(Value::String(text));
        }
    }
    Ok(())
}

/// A PostgreSQL `timestamptz` as text (`2026-11-07 10:00:00.123+00`).
pub(crate) fn parse_timestamp(text: &str) -> Result<jiff::Timestamp, String> {
    let iso = text.replacen(' ', "T", 1);
    let iso = if iso.len() > 3 && matches!(iso.as_bytes()[iso.len() - 3], b'+' | b'-') {
        format!("{iso}:00")
    } else {
        iso
    };
    iso.parse().map_err(|e: jiff::Error| format!("timestamp {text}: {e}"))
}

/// The index rows of one record's `values` (in `columns` order), and how many were cut.
pub fn rows_of(
    columns: &[Column],
    values: &[Option<Value>],
    text_config: &str,
    max_bytes: usize,
) -> (Vec<FieldRow>, u64) {
    let mut truncated = 0;
    let rows = columns
        .iter()
        .zip(values)
        .filter_map(|(column, value)| {
            let text = index_text(value.as_ref()?, column.shape, max_bytes)?;
            if text.truncated {
                truncated += 1;
            }
            Some(FieldRow {
                field: column.field,
                config: match column.shape.mode {
                    Mode::Exact => SIMPLE.to_owned(),
                    Mode::Fulltext => text_config.to_owned(),
                },
                text: text.text,
            })
        })
        .collect();
    (rows, truncated)
}

/// Keeps one record's index rows right.
#[derive(Clone)]
pub struct Indexer {
    backend: Arc<dyn SearchBackend>,
    catalog: Arc<FieldTypeCatalog>,
    metrics: Metrics,
}

impl std::fmt::Debug for Indexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Indexer").finish_non_exhaustive()
    }
}

const LOCK_RECORD: &str = "SELECT pg_advisory_xact_lock($1)";

impl Indexer {
    /// An indexer on PostgreSQL, resolving field types in `catalog` (the system catalog; a
    /// collection adds its tenant's entries).
    pub fn new(catalog: FieldTypeCatalog, metrics: Metrics) -> Self {
        Self {
            backend: Arc::new(PgBackend),
            catalog: Arc::new(catalog),
            metrics,
        }
    }

    /// The backend.
    pub fn backend(&self) -> &Arc<dyn SearchBackend> {
        &self.backend
    }

    /// The base field-type catalog.
    pub fn catalog(&self) -> &FieldTypeCatalog {
        &self.catalog
    }

    /// The metrics.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Steps 2 to 4 for the record `record` of the user collection `name`, in `tx`. The caller
    /// commits.
    pub async fn index(
        &self,
        tx: &mut TenantTx<'_>,
        name: &str,
        record: Uuid,
        text_config: &str,
        max_bytes: usize,
    ) -> Result<Outcome, DbError> {
        // Step 2: the definition, `FOR SHARE` on its `collection` row.
        let Some(collection) = definition::load_by_name(tx, name, true).await? else {
            return Ok(Outcome::Skipped);
        };
        if !collection.active {
            return Ok(Outcome::Skipped);
        }
        self.index_in(tx, &collection, record, text_config, max_bytes).await
    }

    /// [`Self::index`] for the collection `collection` by id (a failed record's retry).
    pub async fn index_by_id(
        &self,
        tx: &mut TenantTx<'_>,
        collection: Uuid,
        record: Uuid,
        text_config: &str,
        max_bytes: usize,
    ) -> Result<Outcome, DbError> {
        let Some(found) = definition::load_one(tx, collection).await? else {
            return Ok(Outcome::Skipped);
        };
        self.index(tx, &found.name, record, text_config, max_bytes).await
    }

    /// Steps 3 and 4 for a collection already locked `FOR SHARE` in `tx`.
    pub async fn index_in(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &UserCollection,
        record: Uuid,
        text_config: &str,
        max_bytes: usize,
    ) -> Result<Outcome, DbError> {
        // Step 3.
        sqlx::query(LOCK_RECORD)
            .bind(record_key(collection.id, record))
            .execute(tx.conn())
            .await?;
        let columns = columns(collection, &self.catalog);
        let found = read_values(tx, &collection.name, &columns, Rows::Ids(&[record])).await?;
        // Step 4.
        let Some((_, mut values, _)) = found.into_iter().next() else {
            self.backend.remove_record(tx, collection.id, record).await?;
            return Ok(Outcome::Removed);
        };
        defined_text(tx, &columns, &mut values, &mut std::collections::HashMap::new()).await?;
        let (rows, truncated) = rows_of(&columns, &values, text_config, max_bytes);
        if truncated > 0 {
            self.metrics.truncated.add(truncated, &[]);
        }
        self.backend.replace_record(tx, collection.id, record, &rows).await?;
        self.metrics.indexed.add(rows.len() as u64, &[]);
        Ok(Outcome::Indexed(rows.len()))
    }
}
