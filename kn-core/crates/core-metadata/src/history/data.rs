//! Record history of user collections (spec p2/30): one `data_record_version` row per create, each
//! update that changes a tracked field and delete, in the record's transaction, and what a reader
//! may see of it.
//!
//! Snapshots and changed fields are keyed by field UUID (a companion by `<parent id>#<suffix>`),
//! so a rename keeps its history and a new field reusing a name matches nothing. A key turns into
//! the current name only here, at read, and a key with no current field is dropped. Nothing in
//! this module reads a control table: the [`CollectionIdentity`] carries what it needs (Seams).

use std::collections::BTreeMap;

use core_model::{Collection, CollectionIdentity, Field};
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Change, ChangeSource, ChangeType, Version, VersionRow, Window, to_version};
use crate::error::WriteError;
use crate::store::{Record, Tx, on_conn};

/// The record's identity: the row says it already, so no snapshot repeats it.
const IDENTITY_FIELDS: [&str; 2] = ["id", "tenantId"];

/// Whether writes to `collection` write versions: a user collection with `trackHistory`. A
/// collection that stopped tracking keeps its versions (R7), so reads ask [`identity`] instead.
pub fn tracked(collection: &Collection) -> bool {
    identity(collection).is_some_and(|identity| identity.track_history)
}

/// A user collection's definition rows; `None` on a system collection, which has no data store.
pub fn identity(collection: &Collection) -> Option<&CollectionIdentity> {
    collection.identity.as_ref()
}

/// The field `field` follows: its parent for a companion (C3), else itself.
fn owner<'c>(collection: &'c Collection, field: &'c Field) -> &'c Field {
    field
        .companion_of
        .as_deref()
        .and_then(|parent| collection.own_field(parent))
        .unwrap_or(field)
}

/// A field that has no value in any snapshot: server-only (so every tenant `secret`) or
/// encrypted (Design → Protected fields, C8).
fn keeps_no_value(field: &Field) -> bool {
    field.spec.server_only || field.spec.encrypted
}

/// A field whose key never reaches `changedFields` (R6).
fn never_reported(field: &Field) -> bool {
    field.spec.server_only
}

/// The snapshot key of the system relationship `orgNode` (kn-dev spec p9/03 R13), which has no
/// field row and so no field UUID: its own name, which no field UUID can equal. Kn-dev spec p9/12
/// R44 finds a deleted record's node by it. It is stored only: never a changed field, never served
/// (no current field answers it, so `project` drops it), never compared by `_diff`.
pub const ORG_NODE_KEY: &str = core_model::tree::ORG_NODE_FIELD;

/// The field key of `field` (C3).
fn key_of(identity: &CollectionIdentity, field: &Field) -> Option<String> {
    match &field.companion_of {
        None => identity.fields.get(field.name()).map(Uuid::to_string),
        Some(parent) => {
            let id = identity.fields.get(parent)?;
            let suffix = field.name().strip_prefix(parent.as_str())?.strip_prefix('_')?;
            Some(format!("{id}#{suffix}"))
        }
    }
}

/// The key of a companion column of field row `id`.
pub fn companion_key(id: Uuid, suffix: &str) -> String {
    format!("{id}#{suffix}")
}

/// What history versions of `collection`: every field but the record's identity and what the
/// platform derives, which also stays out of `_diff`, so a change to it alone writes no version.
fn versioned(collection: &Collection) -> impl Iterator<Item = &Field> {
    collection
        .fields
        .iter()
        .filter(|f| !IDENTITY_FIELDS.contains(&f.name()) && !owner(collection, f).entry.is_platform_derived())
}

/// What `changedFields` and `_diff` compare: versioned non-audit fields, without server-only and
/// encrypted ones. An encrypted field is listed when supplied, compared with nothing (C8).
fn compared(collection: &Collection) -> impl Iterator<Item = &Field> {
    versioned(collection).filter(|f| {
        let owner = owner(collection, f);
        !f.audit && !never_reported(owner) && !owner.spec.encrypted
    })
}

/// `record` as a snapshot: its values by field key.
pub fn snapshot(collection: &Collection, record: &Record) -> Map<String, Value> {
    let Some(identity) = identity(collection) else {
        return Map::new();
    };
    let mut snapshot: Map<String, Value> = versioned(collection)
        .filter(|f| !keeps_no_value(owner(collection, f)))
        .filter_map(|f| Some((key_of(identity, f)?, record.get(f.name())?.clone())))
        .collect();
    // The record's node, kept for the purge (kn-dev spec p9/12 R44, D19).
    if let Some(node) = record.get(ORG_NODE_KEY).filter(|v| !v.is_null()) {
        snapshot.insert(ORG_NODE_KEY.to_owned(), node.clone());
    }
    snapshot
}

/// The keys of a created record's fields that are not null (R3), and of the encrypted fields
/// `supplied` with a value (C8).
pub fn created_keys(collection: &Collection, record: &Record, supplied: &[String]) -> Vec<String> {
    keys(collection, supplied, |f| {
        record.get(f.name()).is_some_and(|v| !v.is_null())
    })
}

/// The keys of the fields that differ between `before` and `after` (R3), and of the encrypted
/// fields the update `supplied`, whatever their value (C8).
pub fn updated_keys(collection: &Collection, before: &Record, after: &Record, supplied: &[String]) -> Vec<String> {
    keys(collection, supplied, |f| before.get(f.name()) != after.get(f.name()))
}

fn keys(collection: &Collection, supplied: &[String], changed: impl Fn(&Field) -> bool) -> Vec<String> {
    let Some(identity) = identity(collection) else {
        return Vec::new();
    };
    let sealed = versioned(collection).filter(|f| {
        let owner = owner(collection, f);
        owner.spec.encrypted && !never_reported(owner) && !f.audit && supplied.iter().any(|n| n == f.name())
    });
    compared(collection)
        .filter(|f| changed(f))
        .chain(sealed)
        .filter_map(|f| key_of(identity, f))
        .collect()
}

/// `changes` (field names, as the hooks set them) with field keys in place of names (kn-dev spec
/// p4/11 C19): what a version stores, so a later rename keeps the entry. A name with no key is
/// left out, and so is an entry left with none.
pub fn module_keys(collection: &Collection, changes: &[super::ModuleChange]) -> Vec<super::ModuleChange> {
    let Some(identity) = identity(collection) else {
        return Vec::new();
    };
    changes
        .iter()
        .filter_map(|change| {
            let mut fields: Vec<String> = change
                .fields
                .iter()
                .filter_map(|name| key_of(identity, collection.own_field(name)?))
                .collect();
            fields.sort();
            fields.dedup();
            (!fields.is_empty()).then_some(super::ModuleChange {
                principal: change.principal,
                fields,
            })
        })
        .collect()
}

/// One version to write.
#[derive(Clone, Debug)]
pub struct NewDataVersion {
    /// The record.
    pub record_id: Uuid,
    /// What happened.
    pub change_type: ChangeType,
    /// See [`snapshot`].
    pub snapshot: Map<String, Value>,
    /// See [`created_keys`] and [`updated_keys`]; empty on delete.
    pub changed_fields: Vec<String>,
    /// The actor; `None` for a guest or platform write (C5).
    pub changed_by: Option<Uuid>,
    /// The service principal `changed_by` acted through (kn-dev spec p5/01 C17); `None` otherwise.
    pub changed_via: Option<Uuid>,
    /// The write path (C6).
    pub source: ChangeSource,
    /// The flow run whose record tool wrote (kn-dev spec p3/06 C11).
    pub flow_run: Option<Uuid>,
    /// The approval request whose outcome wrote (kn-dev spec p3/11 C10).
    pub approval_request: Option<Uuid>,
    /// The bulk record job whose row wrote (kn-dev spec p6/09 C19).
    pub bulk_job: Option<Uuid>,
    /// The fields each install's hooks set (kn-dev spec p4/11 C19), in the order the hooks ran.
    pub module_changes: Vec<super::ModuleChange>,
}

/// Writes one version in the record's transaction and returns its number; a failure fails the
/// write (C4). The record's row lock serializes the numbers, with the unique key as a backstop.
/// The row's id is random and its time is the clock's, not the transaction's: an id ordered by
/// time would show the time C10 hides, and `now()` would tie a cascade's rows.
pub async fn write_data_version(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    version: NewDataVersion,
) -> Result<i64, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let identity = identity(collection)
        .ok_or_else(|| WriteError::Internal(format!("history: {} is no user collection", collection.name())))?;
    let query = sqlx::query_scalar(
        "INSERT INTO data_record_version (id, tenant_id, collection_id, record_id, version_number, change_type, \
                                          change_source, changed_by, changed_fields, snapshot, created_at, flow_run, \
                                          approval_request_id, module_changes, changed_via, bulk_job_id) \
         SELECT $1, $2, $3, $4, COALESCE(MAX(version_number), 0) + 1, $5, $6, $7, $8::jsonb, $9::jsonb, \
                clock_timestamp(), $10, $11, $12::jsonb, $13, $14 \
         FROM data_record_version WHERE tenant_id = $2 AND collection_id = $3 AND record_id = $4 \
         RETURNING version_number",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(identity.id)
    .bind(version.record_id)
    .bind(version.change_type.as_str())
    .bind(version.source.as_str())
    .bind(version.changed_by)
    .bind(json!(version.changed_fields).to_string())
    .bind(Value::Object(version.snapshot).to_string())
    .bind(version.flow_run)
    .bind(version.approval_request)
    .bind((!version.module_changes.is_empty()).then(|| json!(version.module_changes).to_string()))
    .bind(version.changed_via)
    .bind(version.bulk_job);
    let number: i32 = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
    Ok(i64::from(number))
}

/// The filters of the collection-wide history (C15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// `filter[changeType][eq]`.
    pub change_type: Option<String>,
    /// `filter[recordId][eq]`.
    pub record_id: Option<Uuid>,
}

/// A data version from its row. [`rows`] selects `bulk_job_id` in the `apply_id` slot (a data
/// version has no apply, and the row tuple has no room for a 17th column): it moves to
/// [`Version::bulk_job`] here.
fn to_data_version(row: VersionRow) -> Result<Version, WriteError> {
    let mut version = to_version(row)?;
    version.bulk_job = version.apply_id.take();
    Ok(version)
}

/// A select of whole version rows, as [`to_data_version`] reads them.
macro_rules! rows {
    ($rest:expr) => {
        concat!(
            "SELECT id, collection_id, record_id, version_number::bigint, change_type, change_source, \
             changed_by, changed_fields::text, snapshot::text, \
             to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), NULL::text, bulk_job_id, flow_run, approval_request_id, module_changes::text, changed_via \
             FROM data_record_version ",
            $rest
        )
    };
}

/// The rows of `GET /api/{collection}/_history` (C15).
macro_rules! collection_rows {
    ($order:literal) => {
        rows!(concat!(
            "WHERE tenant_id = $1 AND collection_id = $2 AND ($3::text IS NULL OR change_type = $3) \
             AND ($4::uuid IS NULL OR record_id = $4) ORDER BY ",
            $order,
            " LIMIT $5 OFFSET $6"
        ))
    };
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    Ok(tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid())
}

/// Whether `record_id` has any version: a deleted record's only trace.
pub async fn exists(tx: &mut Tx<'_, '_>, collection_id: Uuid, record_id: Uuid) -> Result<bool, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM data_record_version \
                        WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3)",
    )
    .bind(tenant)
    .bind(collection_id)
    .bind(record_id);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// One page of a record's versions, newest first, and their count: unprojected.
pub async fn list(
    tx: &mut Tx<'_, '_>,
    collection_id: Uuid,
    record_id: Uuid,
    window: Window,
) -> Result<(Vec<Version>, u64), WriteError> {
    let tenant = tenant_of(tx)?;
    let count = sqlx::query_scalar(
        "SELECT count(*) FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3",
    )
    .bind(tenant)
    .bind(collection_id)
    .bind(record_id);
    let total: i64 = on_conn!(tx, |conn| count.fetch_one(conn).await)?;
    let query = sqlx::query_as::<_, VersionRow>(rows!(
        "WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3 \
         ORDER BY version_number DESC LIMIT $4 OFFSET $5"
    ))
    .bind(tenant)
    .bind(collection_id)
    .bind(record_id)
    .bind(window.limit())
    .bind(window.offset());
    let rows: Vec<VersionRow> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok((
        rows.into_iter().map(to_data_version).collect::<Result<_, _>>()?,
        u64::try_from(total).unwrap_or_default(),
    ))
}

/// Version `number` of a record: unprojected.
pub async fn get(
    tx: &mut Tx<'_, '_>,
    collection_id: Uuid,
    record_id: Uuid,
    number: i64,
) -> Result<Option<Version>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_as::<_, VersionRow>(rows!(
        "WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3 AND version_number = $4"
    ))
    .bind(tenant)
    .bind(collection_id)
    .bind(record_id)
    .bind(number);
    let row: Option<VersionRow> = on_conn!(tx, |conn| query.fetch_optional(conn).await)?;
    row.map(to_data_version).transpose()
}

/// One page of a collection's versions and their count (C15): unprojected. `by_time` is false when
/// the reader may not see a version's time, and the order must then not show it either.
pub async fn list_collection(
    tx: &mut Tx<'_, '_>,
    collection_id: Uuid,
    filter: &Filter,
    by_time: bool,
    window: Window,
) -> Result<(Vec<Version>, u64), WriteError> {
    let tenant = tenant_of(tx)?;
    let count = sqlx::query_scalar(
        "SELECT count(*) FROM data_record_version \
         WHERE tenant_id = $1 AND collection_id = $2 AND ($3::text IS NULL OR change_type = $3) \
           AND ($4::uuid IS NULL OR record_id = $4)",
    )
    .bind(tenant)
    .bind(collection_id)
    .bind(filter.change_type.as_deref())
    .bind(filter.record_id);
    let total: i64 = on_conn!(tx, |conn| count.fetch_one(conn).await)?;
    let sql = if by_time {
        collection_rows!("created_at DESC, record_id, version_number DESC")
    } else {
        collection_rows!("record_id, version_number DESC")
    };
    let query = sqlx::query_as::<_, VersionRow>(sql)
        .bind(tenant)
        .bind(collection_id)
        .bind(filter.change_type.as_deref())
        .bind(filter.record_id)
        .bind(window.limit())
        .bind(window.offset());
    let rows: Vec<VersionRow> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok((
        rows.into_iter().map(to_data_version).collect::<Result<_, _>>()?,
        u64::try_from(total).unwrap_or_default(),
    ))
}

/// The current fields by key. A name two fields claim is ambiguous, so neither answers.
fn current_keys<'c>(collection: &'c Collection, identity: &CollectionIdentity) -> BTreeMap<String, &'c Field> {
    let mut claims: BTreeMap<&str, u32> = BTreeMap::new();
    for field in &collection.fields {
        *claims.entry(field.name()).or_default() += 1;
    }
    collection
        .fields
        .iter()
        .filter(|f| claims.get(f.name()) == Some(&1))
        .filter_map(|f| Some((key_of(identity, f)?, f)))
        .collect()
}

/// Read step 4's snapshot: the readable, unprotected keys, under their current names. `admits` is
/// the reader's field set; a key with no current field is dropped, never default-visible.
pub fn project_snapshot(
    collection: &Collection,
    admits: &dyn Fn(&str) -> bool,
    snapshot: Map<String, Value>,
) -> Map<String, Value> {
    let Some(identity) = identity(collection) else {
        return Map::new();
    };
    let current = current_keys(collection, identity);
    snapshot
        .into_iter()
        .filter_map(|(key, value)| {
            let field = current.get(&key)?;
            let parent = owner(collection, field);
            (admits(parent.name()) && !keeps_no_value(parent)).then(|| (field.name().to_owned(), value))
        })
        .collect()
}

/// Read step 4 on one version: its snapshot and `changedFields` (the two outputs: an encrypted
/// field may be listed with no value), and C10's members.
pub fn project(collection: &Collection, admits: &dyn Fn(&str) -> bool, version: &mut Version) {
    let snapshot = std::mem::take(&mut version.snapshot);
    version.snapshot = project_snapshot(collection, admits, snapshot);
    let changed = std::mem::take(&mut version.changed_fields);
    if let Some(identity) = identity(collection) {
        let current = current_keys(collection, identity);
        version.changed_fields = changed
            .iter()
            .filter_map(|key| {
                let field = current.get(key)?;
                let parent = owner(collection, field);
                (admits(parent.name()) && !never_reported(parent)).then(|| field.name().to_owned())
            })
            .collect();
        // Kn-dev spec p4/11 C19: the same projection; an entry left with no field is omitted.
        let changes = std::mem::take(&mut version.module_changes);
        version.module_changes = changes
            .into_iter()
            .filter_map(|change| {
                let mut fields: Vec<String> = change
                    .fields
                    .iter()
                    .filter_map(|key| {
                        let field = current.get(key)?;
                        let parent = owner(collection, field);
                        (admits(parent.name()) && !never_reported(parent)).then(|| field.name().to_owned())
                    })
                    .collect();
                fields.sort();
                (!fields.is_empty()).then_some(super::ModuleChange {
                    principal: change.principal,
                    fields,
                })
            })
            .collect();
    }
    let created = version.change_type == ChangeType::Created.as_str();
    let (author, time) = if created {
        ("createdBy", "createdAt")
    } else {
        ("updatedBy", "updatedAt")
    };
    if !admits(author) {
        version.changed_by = None;
        version.changed_via = None;
        version.changed_by_hidden = true;
        if created {
            // Version 1's `updatedBy` is the creator.
            version.snapshot.remove("updatedBy");
        }
    }
    if !admits(time) {
        version.created_at = String::new();
        if created {
            version.snapshot.remove("updatedAt");
        }
    }
}

/// Read step 5 on two projected snapshots: the compared fields that differ, in field order. A key
/// one side lacks was not recorded there, which is no change.
pub fn diff(collection: &Collection, from: &Map<String, Value>, to: &Map<String, Value>) -> Vec<Change> {
    compared(collection)
        .filter_map(|f| {
            let (a, b) = (from.get(f.name())?, to.get(f.name())?);
            (a != b).then(|| Change {
                field: f.name().to_owned(),
                from: a.clone(),
                to: b.clone(),
            })
        })
        .collect()
}

/// A deleted collection's versions (R8). The caller runs this after the drop statement, whose lock
/// waits for in-flight writers.
pub async fn remove_collection(tx: &mut TenantTx<'_>, collection_id: Uuid) -> Result<(), WriteError> {
    sqlx::query("DELETE FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(collection_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Takes `keys` out of a collection's versions, tracked or not: a deleted field's values do not
/// outlive it (Design → Protected fields). The caller runs this after the `DROP COLUMN`, whose
/// lock waits for in-flight writers; the bumped definition refuses any that start later.
pub async fn remove_keys(tx: &mut TenantTx<'_>, collection_id: Uuid, keys: &[String]) -> Result<(), WriteError> {
    sqlx::query(
        "UPDATE data_record_version SET snapshot = snapshot - $3::text[], changed_fields = changed_fields - $3::text[] \
         WHERE tenant_id = $1 AND collection_id = $2 AND (snapshot ?| $3::text[] OR changed_fields ?| $3::text[])",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection_id)
    .bind(keys)
    .execute(tx.conn())
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
