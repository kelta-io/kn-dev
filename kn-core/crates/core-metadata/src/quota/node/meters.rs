//! A quota's counter, built in the write that defines it (kn-dev spec p9/11 R10, R34).
//!
//! A `records` node quota counts rows of its collection per node in `org_node_usage`; a member
//! quota counts rows per owner, tenant-wide, in `member_quota_usage`. Both are kept by the
//! statement triggers kn-db's `DdlOp::AddNodeMeter` installs on the collection's table, which run
//! `public.kn_node_meter()` (migration 0150). The trigger reads the quota row's `meter_table`,
//! `where_columns` and (member quotas) `owner_column`, which [`stamp`] writes at save from the
//! collection's definition, so no value is rendered into DDL.
//!
//! A save that changes what is counted (a create, an activation, a new collection or `where`)
//! runs, in a DDL session on the root binding: `LockTableShare` on the table (no writer is in
//! flight), `RebuildNodeMeter` (the counter from a grouped count), `AddNodeMeter`. A deactivation
//! or a delete empties the counter, and `DropNodeMeter` goes once no active quota of either kind
//! names the table.

use std::time::Duration;

use core_model::Collection;
use core_storage::definition;
use core_storage::engine;
use kn_db::{DdlOp, Meter};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::definitions::tenant_tx;
use crate::error::WriteError;
use crate::fields::tenant_catalog;
use crate::store::{Tx, on_conn};

/// What a quota counts, as the trigger reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Counted {
    /// The collection's table.
    pub table: String,
    /// `where`, field names mapped to columns; `None` counts every row.
    pub where_columns: Option<Value>,
    /// The owner's column (member quotas).
    pub owner_column: Option<String>,
}

/// The resolved tenant data collection `name`, with its tenant's field types; `None` when there
/// is none.
pub async fn user_collection(
    registry: &core_model::SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    let Some(mut user) = definition::load_by_name(tenant_tx(tx)?, name, false).await? else {
        return Ok(None);
    };
    let catalog = tenant_catalog(registry, tx).await?;
    user.field_types = catalog.entries().cloned().collect();
    user.resolve(registry)
        .map(Some)
        .map_err(|problems| WriteError::Internal(problems.join("; ")))
}

/// `where` (field → values) with each field's column; a field the collection does not have is
/// left as named (the save check refused it already).
pub fn where_columns(collection: &Collection, matching: Option<&Value>) -> Option<Value> {
    let object = matching.and_then(Value::as_object)?;
    let mapped: Map<String, Value> = object
        .iter()
        .map(|(field, values)| {
            let column = collection
                .field(field)
                .map_or_else(|| field.clone(), |f| f.column.clone());
            (column, values.clone())
        })
        .collect();
    Some(Value::Object(mapped))
}

/// What a quota on `collection` counts: its table, `where` by column, and the owner's column of
/// `owner_field` (a member quota).
pub fn counted(collection: &Collection, matching: Option<&Value>, owner_field: Option<&str>) -> Counted {
    Counted {
        table: collection.table().to_owned(),
        where_columns: where_columns(collection, matching),
        // An audit field (`createdBy`) is no definition field: its column is its snake-case name.
        owner_column: owner_field.map(|f| {
            collection
                .field(f)
                .map_or_else(|| core_model::spec::snake_case(f), |field| field.column.clone())
        }),
    }
}

/// Which quota table a counter belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `node_quota`.
    Node,
    /// `member_quota`.
    Member,
}

/// Writes the quota row's counted columns (core's, never served).
pub async fn stamp(tx: &mut Tx<'_, '_>, kind: Kind, id: Uuid, counted: Option<&Counted>) -> Result<(), WriteError> {
    let (table, columns, owner) = match counted {
        Some(c) => (
            Some(c.table.as_str()),
            c.where_columns.clone(),
            c.owner_column.as_deref(),
        ),
        None => (None, None, None),
    };
    let query = match kind {
        Kind::Node => sqlx::query("UPDATE node_quota SET meter_table = $2, where_columns = $3 WHERE id = $1")
            .bind(id)
            .bind(table)
            .bind(columns),
        Kind::Member => {
            sqlx::query("UPDATE member_quota SET meter_table = $2, where_columns = $3, owner_column = $4 WHERE id = $1")
                .bind(id)
                .bind(table)
                .bind(columns)
                .bind(owner)
        }
    };
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// Whether an active quota other than `except`, of either kind, counts `table`.
async fn still_counted(tx: &mut Tx<'_, '_>, table: &str, except: Uuid) -> Result<bool, WriteError> {
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM node_quota WHERE meter_table = $1 AND active AND meter = 'records' AND id <> $2) \
         OR EXISTS (SELECT 1 FROM member_quota WHERE meter_table = $1 AND active AND owner_column IS NOT NULL AND id <> $2)",
    )
    .bind(table)
    .bind(except);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// Whether the tenant's data schema holds `table`.
async fn table_exists(tx: &mut Tx<'_, '_>, table: &str) -> Result<bool, WriteError> {
    let tenant = tenant_tx(tx)?;
    let schema = tenant.data_schema().as_str().to_owned();
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_tables WHERE schemaname = $1 AND tablename = $2)",
    )
    .bind(schema)
    .bind(table);
    Ok(query.fetch_one(tenant.conn()).await?)
}

fn meter_of(kind: Kind, id: Uuid) -> Meter {
    match kind {
        Kind::Node => Meter::NodeQuota(id),
        Kind::Member => Meter::MemberQuota(id),
    }
}

/// R10: builds quota `id`'s counter on `now` (an active quota's table, `None` when it counts
/// nothing any more) and lets go of `previous` (the table it counted before) when no other
/// active quota counts it.
pub async fn rebuild(
    tx: &mut Tx<'_, '_>,
    lock_timeout: Duration,
    kind: Kind,
    id: Uuid,
    now: Option<&str>,
    previous: Option<&str>,
) -> Result<(), WriteError> {
    let mut ops = Vec::new();
    match now {
        Some(table) => {
            ops.push(DdlOp::LockTableShare {
                table: table.to_owned(),
            });
            ops.push(DdlOp::RebuildNodeMeter {
                table: table.to_owned(),
                meter: meter_of(kind, id),
                fill: true,
            });
            ops.push(DdlOp::AddNodeMeter {
                table: table.to_owned(),
            });
        }
        None => {
            // Emptying names no table: the rows go by the quota's id.
            ops.push(DdlOp::RebuildNodeMeter {
                table: previous.unwrap_or("unused").to_owned(),
                meter: meter_of(kind, id),
                fill: false,
            });
        }
    }
    if let Some(previous) = previous.filter(|p| Some(*p) != now)
        && !still_counted(tx, previous, id).await?
        && table_exists(tx, previous).await?
    {
        ops.push(DdlOp::DropNodeMeter {
            table: previous.to_owned(),
        });
    }
    engine::apply(tenant_tx(tx)?, lock_timeout, &ops)
        .await
        .map_err(|error| WriteError::Internal(error.to_string()))
}

/// The stored `meter_table` of quota `id`.
pub async fn stored_table(tx: &mut Tx<'_, '_>, kind: Kind, id: Uuid) -> Result<Option<String>, WriteError> {
    let query = match kind {
        Kind::Node => sqlx::query_scalar::<_, Option<String>>("SELECT meter_table FROM node_quota WHERE id = $1"),
        Kind::Member => sqlx::query_scalar::<_, Option<String>>("SELECT meter_table FROM member_quota WHERE id = $1"),
    }
    .bind(id);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?.flatten())
}

/// One counter [`recount`] rebuilt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recounted {
    /// Which quota table.
    pub kind: Kind,
    /// The quota's `name`.
    pub name: String,
    /// The table it counts, `None` when its collection is gone (its counter is emptied).
    pub table: Option<String>,
}

/// Rebuilds the counters of the tenant's active counting quotas (R10, R34): every one, or with
/// `missing_only` those never built (`meter_table` null: a member quota from before p9/11). The
/// operator's `org-tree recount-usage` runs every one; `migrate`'s `build-quota-meters` the
/// missing ones. One DDL session per quota, in the caller's transaction, on a root binding.
pub async fn recount(
    registry: &core_model::SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    lock_timeout: Duration,
    missing_only: bool,
) -> Result<Vec<Recounted>, WriteError> {
    let node = sqlx::query_as::<_, (Uuid, String, Option<String>, Option<Value>, Option<String>)>(
        "SELECT id, name, collection, where_filter, meter_table FROM node_quota \
         WHERE active AND meter = 'records' AND ($1 = false OR meter_table IS NULL) ORDER BY name",
    )
    .bind(missing_only);
    let node = on_conn!(tx, |conn| node.fetch_all(conn).await)?;
    let member = sqlx::query_as::<_, (Uuid, String, Option<String>, Option<Value>, Option<String>)>(
        "SELECT id, name, collection, where_filter, meter_table FROM member_quota \
         WHERE active AND ($1 = false OR meter_table IS NULL) ORDER BY name",
    )
    .bind(missing_only);
    let member = on_conn!(tx, |conn| member.fetch_all(conn).await)?;
    let rows = node
        .into_iter()
        .map(|row| (Kind::Node, row))
        .chain(member.into_iter().map(|row| (Kind::Member, row)));
    let mut done = Vec::new();
    for (kind, (id, name, collection, matching, previous)) in rows {
        let collection = match collection {
            Some(collection) => user_collection(registry, tx, &collection).await?,
            None => None,
        };
        let counted = collection.as_ref().map(|c| {
            let owner = match kind {
                Kind::Node => None,
                Kind::Member => Some(c.spec.owner.as_ref().map_or("createdBy", |o| o.field.as_str())),
            };
            self::counted(c, matching.as_ref(), owner)
        });
        stamp(tx, kind, id, counted.as_ref()).await?;
        let table = counted.map(|c| c.table);
        rebuild(tx, lock_timeout, kind, id, table.as_deref(), previous.as_deref()).await?;
        done.push(Recounted { kind, name, table });
    }
    Ok(done)
}
