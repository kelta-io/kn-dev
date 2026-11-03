//! Metadata history (spec p1/03 → History contract, contract item 5): one `record_version` row
//! per committed create, update or delete of a record in a `config` collection, in the write's
//! transaction; and the reads behind `_history`, `_diff` and `_revert` (slice p1/08 mounts
//! them).
//!
//! Version numbers count from 1 per (tenant, collection, record). The write's own row lock
//! serializes them (an `UPDATE` or `DELETE` holds it; a create is version 1), with the unique
//! key as a backstop (Q23): no advisory lock.

use core_model::{Collection, Kind};
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::WriteError;
use crate::store::{self, Record, Tx, on_conn};

/// `change_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeType {
    /// A create.
    Created,
    /// An update that changed a tracked attribute.
    Updated,
    /// A delete.
    Deleted,
}

impl ChangeType {
    /// The column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeType::Created => "CREATED",
            ChangeType::Updated => "UPDATED",
            ChangeType::Deleted => "DELETED",
        }
    }
}

/// `change_source`: which write path (C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeSource {
    /// HTTP.
    Api,
    /// Flows.
    Workflow,
    /// `migrate` and other platform writers.
    System,
    /// The converter's import.
    Import,
}

impl ChangeSource {
    /// The column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeSource::Api => "API",
            ChangeSource::Workflow => "WORKFLOW",
            ChangeSource::System => "SYSTEM",
            ChangeSource::Import => "IMPORT",
        }
    }
}

/// Whether writes to `collection` get history: `config` collections only (C11).
pub fn tracked(collection: &Collection) -> bool {
    collection.kind() == Kind::Config
}

/// The attributes history compares and snapshots: every field but the audit fields and the
/// server-only ones (R31, R5).
pub fn tracked_fields(collection: &Collection) -> impl Iterator<Item = &str> {
    collection
        .fields
        .iter()
        .filter(|f| !f.audit && !f.spec.server_only && !f.entry.computed)
        .map(|f| f.name())
}

/// `record` without server-only fields: a snapshot (R31).
pub fn snapshot(collection: &Collection, record: &Record) -> Record {
    let server_only = collection.server_only();
    record
        .iter()
        .filter(|(k, _)| !server_only.contains(k) && !collection.field(k).is_some_and(|field| field.entry.computed))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The tracked attributes that differ between `before` and `after`, in field order.
pub fn changed_fields(collection: &Collection, before: &Record, after: &Record) -> Vec<String> {
    tracked_fields(collection)
        .filter(|f| before.get(*f) != after.get(*f))
        .map(str::to_owned)
        .collect()
}

/// The tracked attributes of a created record that are not null.
pub fn created_fields(collection: &Collection, record: &Record) -> Vec<String> {
    tracked_fields(collection)
        .filter(|f| record.get(*f).is_some_and(|v| !v.is_null()))
        .map(str::to_owned)
        .collect()
}

/// One version to write.
#[derive(Clone, Debug)]
pub struct NewVersion<'a> {
    /// The record.
    pub record_id: Uuid,
    /// What happened.
    pub change_type: ChangeType,
    /// The record after the change (before it, for a delete).
    pub record: &'a Record,
    /// See [`changed_fields`] and [`created_fields`]; empty on delete.
    pub changed_fields: Vec<String>,
    /// The principal, `None` for a platform write (C27).
    pub changed_by: Option<Uuid>,
    /// The write path.
    pub source: ChangeSource,
}

/// The definition row id of `collection` in the transaction's tenant.
pub async fn collection_row_id(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Uuid>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let query = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = $2")
        .bind(tenant)
        .bind(name);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

/// Writes one version in the write's transaction and returns its number. A failure fails the
/// write (C12).
pub async fn write_version(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    version: NewVersion<'_>,
) -> Result<i64, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let collection_id = collection_row_id(tx, collection.name()).await?.ok_or_else(|| {
        WriteError::Internal(format!(
            "history: collection {} has no definition row in this tenant",
            collection.name()
        ))
    })?;
    let snapshot = Value::Object(snapshot(collection, version.record)).to_string();
    let changed = json!(version.changed_fields).to_string();
    let query = sqlx::query_scalar(
        "INSERT INTO record_version (id, tenant_id, collection_id, record_id, version_number, change_type, \
                                     change_source, changed_by, changed_fields, snapshot) \
         SELECT $1, $2, $3, $4, COALESCE(MAX(version_number), 0) + 1, $5, $6, $7, $8::jsonb, $9::jsonb \
         FROM record_version WHERE tenant_id = $2 AND collection_id = $3 AND record_id = $4 \
         RETURNING version_number",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(collection_id)
    .bind(version.record_id)
    .bind(version.change_type.as_str())
    .bind(version.source.as_str())
    .bind(version.changed_by)
    .bind(changed)
    .bind(snapshot);
    let number: i32 = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
    Ok(i64::from(number))
}

/// One stored version: a `record-versions` resource (`kn-protocol` record-version.v1).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// The row's id (the resource id).
    #[serde(skip)]
    pub id: Uuid,
    /// The collection's definition row id in the tenant.
    pub collection_id: Uuid,
    /// The record.
    pub record_id: Uuid,
    /// From 1.
    pub version_number: i64,
    /// `CREATED`, `UPDATED`, `DELETED`.
    pub change_type: String,
    /// `API`, `WORKFLOW`, `SYSTEM`, `IMPORT`.
    pub change_source: String,
    /// The principal, or `null`.
    pub changed_by: Option<Uuid>,
    /// See [`NewVersion::changed_fields`].
    pub changed_fields: Vec<String>,
    /// The record after the change (before it, for a delete).
    pub snapshot: Map<String, Value>,
    /// When the version was written (RFC 3339).
    pub created_at: String,
}

/// Who may read a record's history: a read of the record itself (C15). Slice p1/08 implements
/// it with its authorization; Phase 1's object checks arrive with Cedar (Phase 2).
pub trait RecordAccess: Sync {
    /// Whether the caller may read record `id` of `collection`.
    fn can_read(&self, collection: &Collection, id: Uuid) -> bool;
}

type VersionRow = (
    Uuid,
    Uuid,
    Uuid,
    i64,
    String,
    String,
    Option<Uuid>,
    String,
    String,
    String,
);

fn to_version(row: VersionRow) -> Result<Version, WriteError> {
    let (
        id,
        collection_id,
        record_id,
        version_number,
        change_type,
        change_source,
        changed_by,
        changed,
        snapshot,
        created_at,
    ) = row;
    Ok(Version {
        id,
        collection_id,
        record_id,
        version_number,
        change_type,
        change_source,
        changed_by,
        changed_fields: serde_json::from_str(&changed).map_err(|e| WriteError::Internal(e.to_string()))?,
        snapshot: serde_json::from_str(&snapshot).map_err(|e| WriteError::Internal(e.to_string()))?,
        created_at,
    })
}

async fn versions(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    number: Option<i64>,
) -> Result<Vec<Version>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let query = sqlx::query_as::<_, VersionRow>(
        "SELECT v.id, v.collection_id, v.record_id, v.version_number::bigint, v.change_type, v.change_source, \
                v.changed_by, v.changed_fields::text, v.snapshot::text, \
                to_char(v.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = $2 AND v.record_id = $3 \
           AND ($4::bigint IS NULL OR v.version_number = $4) \
         ORDER BY v.version_number DESC",
    )
    .bind(tenant)
    .bind(collection.name())
    .bind(record_id)
    .bind(number);
    let rows: Vec<VersionRow> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    rows.into_iter().map(to_version).collect()
}

fn authorize(access: &dyn RecordAccess, collection: &Collection, id: Uuid) -> Result<(), WriteError> {
    if access.can_read(collection, id) {
        Ok(())
    } else {
        Err(WriteError::NotFound)
    }
}

/// `GET /api/{collection}/{id}/_history`: the versions, newest first. They stay readable after
/// the record is deleted; a record with no version in this tenant is `404`.
pub async fn list(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    access: &dyn RecordAccess,
) -> Result<Vec<Version>, WriteError> {
    authorize(access, collection, record_id)?;
    let found = versions(tx, collection, record_id, None).await?;
    if found.is_empty() {
        return Err(WriteError::NotFound);
    }
    Ok(found)
}

/// `GET /api/{collection}/{id}/_history/{version}`.
pub async fn get(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    number: i64,
    access: &dyn RecordAccess,
) -> Result<Version, WriteError> {
    authorize(access, collection, record_id)?;
    versions(tx, collection, record_id, Some(number))
        .await?
        .into_iter()
        .next()
        .ok_or(WriteError::NotFound)
}

/// One changed attribute of a diff.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// The field.
    pub field: String,
    /// The value at `from`.
    pub from: Value,
    /// The value at `to`.
    pub to: Value,
}

/// `GET /api/{collection}/{id}/_diff?from={version}&to={version|current}`: the tracked
/// attributes that differ, in field order (`to: None` is the current record; `404` once it
/// is deleted).
pub async fn diff(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    from: i64,
    to: Option<i64>,
    access: &dyn RecordAccess,
) -> Result<Vec<Change>, WriteError> {
    let from = get(tx, collection, record_id, from, access).await?.snapshot;
    let to = match to {
        Some(n) => get(tx, collection, record_id, n, access).await?.snapshot,
        None => snapshot(
            collection,
            &store::find(tx, collection, record_id, false)
                .await?
                .ok_or(WriteError::NotFound)?,
        ),
    };
    Ok(tracked_fields(collection)
        .filter_map(|f| {
            let a = from.get(f).cloned().unwrap_or(Value::Null);
            let b = to.get(f).cloned().unwrap_or(Value::Null);
            (a != b).then(|| Change {
                field: f.to_owned(),
                from: a,
                to: b,
            })
        })
        .collect())
}

/// The body a revert writes: the snapshot's attributes the collection still has, without
/// audit, server-only, system-maintained and immutable fields.
pub fn revert_body(collection: &Collection, snapshot: &Map<String, Value>) -> Record {
    collection
        .fields
        .iter()
        .filter(|f| !f.audit && !f.spec.server_only && !f.spec.system_maintained && !collection.is_immutable(f.name()))
        .filter_map(|f| snapshot.get(f.name()).map(|v| (f.name().to_owned(), v.clone())))
        .collect()
}

#[cfg(test)]
mod tests;
