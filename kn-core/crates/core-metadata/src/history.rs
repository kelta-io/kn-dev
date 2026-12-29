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

pub mod data;

pub use data::write_data_version;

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
    /// An erasure anonymized the record (kn-dev spec p10/08 R14).
    Erased,
}

impl ChangeType {
    /// The column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeType::Created => "CREATED",
            ChangeType::Updated => "UPDATED",
            ChangeType::Deleted => "DELETED",
            ChangeType::Erased => "ERASED",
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
    /// A configuration apply (spec p2/31 R34).
    Apply,
    /// An approval's outcome (kn-dev spec p3/11 C10): a field update of a submit, a decision or a
    /// recall, attributed to the acting user.
    Approval,
    /// A bulk record job's row (kn-dev spec p6/09 C19), attributed to the job's owner.
    Bulk,
    /// A calculation run's result row (kn-dev spec p10/06 R10), attributed to the run's owner.
    Calculation,
    /// An erasure's anonymizing write (kn-dev spec p10/08 R12).
    Erasure,
    /// A re-validation run's re-pin of a record (kn-dev spec p10/11 R39), as the caller.
    Revalidation,
}

impl ChangeSource {
    /// The column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeSource::Api => "API",
            ChangeSource::Workflow => "WORKFLOW",
            ChangeSource::System => "SYSTEM",
            ChangeSource::Import => "IMPORT",
            ChangeSource::Apply => "APPLY",
            ChangeSource::Approval => "APPROVAL",
            ChangeSource::Bulk => "BULK",
            ChangeSource::Calculation => "CALCULATION",
            ChangeSource::Erasure => "ERASURE",
            ChangeSource::Revalidation => "REVALIDATION",
        }
    }
}

/// The rows of one page of versions (`page[size]` and the rows before it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// Rows on the page.
    pub size: u64,
    /// Rows before it.
    pub skip: u64,
}

impl Window {
    fn limit(self) -> i64 {
        i64::try_from(self.size).unwrap_or(i64::MAX)
    }

    fn offset(self) -> i64 {
        i64::try_from(self.skip).unwrap_or(i64::MAX)
    }
}

/// Whether writes to `collection` get metadata history: `config` collections only (C11). A user
/// collection's records have their own store ([`data`]).
pub fn tracked(collection: &Collection) -> bool {
    collection.kind() == Kind::Config
}

/// The attributes history compares and snapshots: every field but the audit fields and the
/// server-only ones (R31, R5).
pub fn tracked_fields(collection: &Collection) -> impl Iterator<Item = &str> {
    collection
        .fields
        .iter()
        .filter(|f| !f.audit && !f.spec.server_only && !f.spec.encrypted && !f.entry.computed)
        .map(|f| f.name())
}

/// `record` without server-only fields: a snapshot (R31).
pub fn snapshot(collection: &Collection, record: &Record) -> Record {
    let withheld = collection.withheld();
    record
        .iter()
        .filter(|(k, _)| !withheld.contains(k) && !collection.field(k).is_some_and(|field| field.entry.computed))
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
    /// The apply that wrote the version (spec p2/31 R34).
    pub apply_id: Option<Uuid>,
    /// The flow run whose record tool wrote (kn-dev spec p3/06 C11).
    pub flow_run: Option<Uuid>,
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
    let collection_id = collection_row_id(tx, collection.name()).await?.ok_or_else(|| {
        WriteError::Internal(format!(
            "history: collection {} has no definition row in this tenant",
            collection.name()
        ))
    })?;
    write_version_of(tx, collection, collection_id, version).await
}

/// [`write_version`] of a collection whose definition row id the caller holds.
pub(crate) async fn write_version_of(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    collection_id: Uuid,
    version: NewVersion<'_>,
) -> Result<i64, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let snapshot = Value::Object(snapshot(collection, version.record)).to_string();
    let changed = json!(version.changed_fields).to_string();
    let query = sqlx::query_scalar(
        "INSERT INTO record_version (id, tenant_id, collection_id, record_id, version_number, change_type, \
                                     change_source, changed_by, changed_fields, snapshot, field_ids, apply_id, flow_run) \
         SELECT $1, $2, $3, $4, COALESCE(MAX(version_number), 0) + 1, $5, $6, $7, $8::jsonb, $9::jsonb, \
                (SELECT jsonb_object_agg(f.name, f.id) FROM field f \
                 WHERE f.tenant_id = $2 AND f.collection_id = $3), $10, $11 \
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
    .bind(snapshot)
    .bind(version.apply_id)
    .bind(version.flow_run);
    let number: i32 = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
    Ok(i64::from(number))
}

/// The most versions one statement of [`write_created_versions`] writes.
const MAX_ROWS: usize = 1000;

/// A record its transaction created: its first version.
#[derive(Clone, Debug)]
pub(crate) struct CreatedVersion<'a> {
    /// The record's id, made in this transaction.
    pub record_id: Uuid,
    /// The record as stored.
    pub record: &'a Record,
    /// See [`created_fields`].
    pub changed_fields: Vec<String>,
}

/// The first versions of records created in this transaction, in a statement per 1000 records: the
/// rows [`write_version`] would write one by one. Their ids are new, so each is version 1; the
/// unique key refuses a record that has a version already.
pub(crate) async fn write_created_versions(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    collection_id: Uuid,
    versions: &[CreatedVersion<'_>],
    changed_by: Option<Uuid>,
    source: ChangeSource,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    for chunk in versions.chunks(MAX_ROWS) {
        let query = sqlx::query(
            "INSERT INTO record_version (id, tenant_id, collection_id, record_id, version_number, change_type, \
                                         change_source, changed_by, changed_fields, snapshot, field_ids) \
             SELECT v.id, $1, $2, v.record_id, 1, $3, $4, $5, v.changed_fields::jsonb, v.snapshot::jsonb, names.ids \
             FROM unnest($6::uuid[], $7::uuid[], $8::text[], $9::text[]) AS v(id, record_id, changed_fields, snapshot) \
             CROSS JOIN (SELECT jsonb_object_agg(f.name, f.id) AS ids FROM field f \
                         WHERE f.tenant_id = $1 AND f.collection_id = $2) names",
        )
        .bind(tenant)
        .bind(collection_id)
        .bind(ChangeType::Created.as_str())
        .bind(source.as_str())
        .bind(changed_by)
        .bind(chunk.iter().map(|_| Uuid::now_v7()).collect::<Vec<Uuid>>())
        .bind(chunk.iter().map(|v| v.record_id).collect::<Vec<Uuid>>())
        .bind(
            chunk
                .iter()
                .map(|v| json!(v.changed_fields).to_string())
                .collect::<Vec<String>>(),
        )
        .bind(
            chunk
                .iter()
                .map(|v| Value::Object(snapshot(collection, v.record)).to_string())
                .collect::<Vec<String>>(),
        );
        on_conn!(tx, |conn| query.execute(conn).await)?;
    }
    Ok(())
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
    /// `API`, `WORKFLOW`, `SYSTEM`, `IMPORT`, `APPLY`, `APPROVAL`.
    pub change_source: String,
    /// The apply that wrote the version (spec p2/31 R34).
    pub apply_id: Option<Uuid>,
    /// The flow run whose record tool wrote the version (kn-dev spec p3/06 C11).
    #[serde(skip)]
    pub flow_run: Option<Uuid>,
    /// The approval request whose outcome wrote the version (kn-dev spec p3/11 C10).
    #[serde(skip)]
    pub approval_request: Option<Uuid>,
    /// The bulk record job whose row wrote the version (kn-dev spec p6/09 C19).
    #[serde(skip)]
    pub bulk_job: Option<Uuid>,
    /// The principal, or `null`.
    pub changed_by: Option<Uuid>,
    /// The service principal `changed_by` acted through (kn-dev spec p5/01 C17); projected away
    /// with `changed_by`.
    #[serde(skip)]
    pub changed_via: Option<Uuid>,
    /// See [`NewVersion::changed_fields`].
    pub changed_fields: Vec<String>,
    /// The record after the change (before it, for a delete).
    pub snapshot: Map<String, Value>,
    /// When the version was written (RFC 3339); empty once projected away.
    pub created_at: String,
    /// Name to field identity at write time; `None` on a row written before the map existed.
    #[serde(skip)]
    pub field_ids: Option<Map<String, Value>>,
    /// `changedBy` was projected away, not `null`.
    #[serde(skip)]
    pub changed_by_hidden: bool,
    /// The fields each install's hooks set on this version, with the install's service principal
    /// (kn-dev spec p4/11 C19); empty when no hook set one, and on every system collection.
    #[serde(skip)]
    pub module_changes: Vec<ModuleChange>,
}

/// The fields one install's before-save hooks set on a version (kn-dev spec p4/11 C19).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ModuleChange {
    /// The install's service principal.
    pub principal: Uuid,
    /// The fields its hooks set, sorted.
    pub fields: Vec<String>,
}

/// Who may read a record's history: a read of the record itself (C15). Slice p1/08 implements
/// it with its authorization; Phase 1's object checks arrive with Cedar (Phase 2).
pub trait RecordAccess: Sync {
    /// Whether the caller may read record `id` of `collection`.
    fn can_read(&self, collection: &Collection, id: Uuid) -> bool;

    /// Whether `name`, under the name-to-identity map of the version that holds it, is shown to
    /// the caller (spec p2/24 §5.4). `None` is a row written before the map existed.
    fn shows(&self, _field_ids: Option<&Map<String, Value>>, _name: &str) -> bool {
        true
    }

    /// Whether `name` of the current record is shown (a diff's `to=current` side).
    fn shows_current(&self, _name: &str) -> bool {
        true
    }

    /// Whether this caller sees less than every key (spec p2/24 §5.4).
    fn restricts(&self) -> bool {
        false
    }

    /// Takes from a definition row's snapshot what only the governance tier reads: `formula` and
    /// `picklist` of a `fields` row, since an old version may name a hidden field.
    fn strip(&self, _collection: &Collection, _snapshot: &mut Map<String, Value>) {}

    /// Projects a version's own members: `createdAt` follows `updatedAt`, `changedBy` follows
    /// `updatedBy`.
    fn project(&self, _version: &mut Version) {}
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
    Option<String>,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<Uuid>,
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
        field_ids,
        apply_id,
        flow_run,
        approval_request,
        module_changes,
        changed_via,
    ) = row;
    Ok(Version {
        id,
        collection_id,
        record_id,
        version_number,
        change_type,
        change_source,
        apply_id,
        flow_run,
        approval_request,
        bulk_job: None,
        changed_by,
        changed_via,
        changed_fields: serde_json::from_str(&changed).map_err(|e| WriteError::Internal(e.to_string()))?,
        snapshot: serde_json::from_str(&snapshot).map_err(|e| WriteError::Internal(e.to_string()))?,
        created_at,
        field_ids: field_ids
            .map(|ids| serde_json::from_str(&ids))
            .transpose()
            .map_err(|e| WriteError::Internal(e.to_string()))?,
        changed_by_hidden: false,
        module_changes: module_changes
            .map(|changes| serde_json::from_str(&changes))
            .transpose()
            .map_err(|e| WriteError::Internal(e.to_string()))?
            .unwrap_or_default(),
    })
}

async fn versions(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    number: Option<i64>,
    window: Option<Window>,
) -> Result<Vec<Version>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let query = sqlx::query_as::<_, VersionRow>(
        "SELECT v.id, v.collection_id, v.record_id, v.version_number::bigint, v.change_type, v.change_source, \
                v.changed_by, v.changed_fields::text, v.snapshot::text, \
                to_char(v.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), v.field_ids::text, v.apply_id, v.flow_run, NULL::uuid, NULL::text, NULL::uuid \
         FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = $2 AND v.record_id = $3 \
           AND ($4::bigint IS NULL OR v.version_number = $4) \
         ORDER BY v.version_number DESC LIMIT $5 OFFSET $6",
    )
    .bind(tenant)
    .bind(collection.name())
    .bind(record_id)
    .bind(number)
    .bind(window.map(Window::limit))
    .bind(window.map_or(0, Window::offset));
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

/// The number of versions of a record, in this tenant.
async fn count(tx: &mut Tx<'_, '_>, collection: &Collection, record_id: Uuid) -> Result<u64, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    let query = sqlx::query_scalar(
        "SELECT count(*) FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = $2 AND v.record_id = $3",
    )
    .bind(tenant)
    .bind(collection.name())
    .bind(record_id);
    let total: i64 = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
    Ok(u64::try_from(total).unwrap_or_default())
}

/// `GET /api/{collection}/{id}/_history`: one page of the versions, newest first, and their
/// count. They stay readable after the record is deleted; a record with no version in this
/// tenant is `404`.
pub async fn list(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    window: Window,
    access: &dyn RecordAccess,
) -> Result<(Vec<Version>, u64), WriteError> {
    authorize(access, collection, record_id)?;
    let total = count(tx, collection, record_id).await?;
    if total == 0 {
        // Kn-dev spec ops/tenant-provisioning A6: a package row the tenant never touched.
        if collection.shares_package_rows() && store::find(tx, collection, record_id, false).await?.is_some() {
            return Ok((Vec::new(), 0));
        }
        return Err(WriteError::NotFound);
    }
    let mut found = versions(tx, collection, record_id, None, Some(window)).await?;
    found
        .iter_mut()
        .for_each(|version| project(access, collection, version));
    Ok((found, total))
}

/// `GET /api/{collection}/{id}/_history/{version}`.
pub async fn get(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    number: i64,
    access: &dyn RecordAccess,
) -> Result<Version, WriteError> {
    let mut found = stored(tx, collection, record_id, number, access).await?;
    project(access, collection, &mut found);
    Ok(found)
}

/// One stored version of a record the caller may read, unprojected.
async fn stored(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record_id: Uuid,
    number: i64,
    access: &dyn RecordAccess,
) -> Result<Version, WriteError> {
    authorize(access, collection, record_id)?;
    versions(tx, collection, record_id, Some(number), None)
        .await?
        .into_iter()
        .next()
        .ok_or(WriteError::NotFound)
}

/// A version as `access` may see it: a key by the identity it had at write time, so a name reused
/// by a new field cannot unlock the old one's values.
fn project(access: &dyn RecordAccess, collection: &Collection, version: &mut Version) {
    // Spec p2/21 R6: projection is current, so a field withheld now leaves an older snapshot.
    let withheld = collection.withheld();
    version.snapshot.retain(|name, _| !withheld.contains(name));
    version.changed_fields.retain(|name| !withheld.contains(name));
    let ids = version.field_ids.take();
    version.snapshot.retain(|name, _| access.shows(ids.as_ref(), name));
    version.changed_fields.retain(|name| access.shows(ids.as_ref(), name));
    access.strip(collection, &mut version.snapshot);
    access.project(version);
    version.field_ids = ids;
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
    let restricted = access.restricts();
    let from = get(tx, collection, record_id, from, access).await?.snapshot;
    let to = match to {
        Some(n) => get(tx, collection, record_id, n, access).await?.snapshot,
        None => {
            let mut current = snapshot(
                collection,
                &store::find(tx, collection, record_id, false)
                    .await?
                    .ok_or(WriteError::NotFound)?,
            );
            current.retain(|name, _| access.shows_current(name));
            access.strip(collection, &mut current);
            current
        }
    };
    Ok(tracked_fields(collection)
        // A key one side omits is omitted from the diff: its absence is not a change.
        .filter(|f| !restricted || (from.contains_key(*f) && to.contains_key(*f)))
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
/// audit, server-only, system-maintained and immutable fields, nor the `personalField` the
/// server sets (spec p2/22 P1; a revert never moves a row between owners, spec p2/41 R20).
pub fn revert_body(collection: &Collection, snapshot: &Map<String, Value>) -> Record {
    revert_fields(collection)
        .filter_map(|f| snapshot.get(f.name()).map(|v| (f.name().to_owned(), v.clone())))
        .collect()
}

/// The fields a revert of `collection` may write: the set a caller must be unrestricted on (spec
/// p2/24 §5.4), decided from the definition, never from stored values.
pub fn revert_fields(collection: &Collection) -> impl Iterator<Item = &core_model::Field> {
    collection.fields.iter().filter(|f| {
        !f.audit
            && !f.spec.server_only
            && !f.spec.encrypted
            && !f.spec.system_maintained
            && !collection.is_immutable(f.name())
            && collection.spec.personal_field.as_deref() != Some(f.name())
    })
}

#[cfg(test)]
mod tests;

/// One entry of the setup audit trail (spec p2/19 R7, C1): a version's facts, never its
/// snapshot. `changed_at` is the writing transaction's time, UTC to the microsecond, exactly
/// as the keyset compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// The version's id.
    pub id: Uuid,
    /// The config type (its collection's name).
    pub collection: String,
    /// The record.
    pub record_id: Uuid,
    /// The record's version number.
    pub version: i64,
    /// `CREATED`, `UPDATED` or `DELETED`.
    pub change_type: String,
    /// The write path.
    pub change_source: String,
    /// The user, `None` for a system write.
    pub changed_by: Option<Uuid>,
    /// The fields the version changed, as stored.
    pub changed_fields: Vec<String>,
    /// RFC 3339, UTC, microseconds.
    pub changed_at: String,
}

/// Which way an audit page reads from its keyset position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditPosition<'a> {
    /// Only entries strictly older than `(changed_at, id)`, the nearest first.
    Before(&'a str, Uuid),
    /// Only entries strictly newer than `(changed_at, id)`, the nearest first.
    After(&'a str, Uuid),
}

/// What one audit page reads. Times are RFC 3339 instants the caller validated.
#[derive(Clone, Debug)]
pub struct AuditQuery<'a> {
    /// The config types the caller may read: no other type's version is ever read.
    pub types: &'a [String],
    /// `filter[recordId][eq]`, or the record of one entry.
    pub record_id: Option<Uuid>,
    /// `filter[actorId][eq]`.
    pub actor: Option<Uuid>,
    /// One entry: its version's id.
    pub entry: Option<Uuid>,
    /// The inclusive lower bound, if any.
    pub since: Option<&'a str>,
    /// The exclusive upper bound, if any.
    pub until: Option<&'a str>,
    /// The keyset position and its direction.
    pub position: Option<AuditPosition<'a>>,
    /// The page size.
    pub limit: i64,
}

type AuditRow = (Uuid, String, Uuid, i64, String, String, Option<Uuid>, String, String);

/// The audit statement's select, joins and filters, before its position and order.
macro_rules! audit_select {
    () => {
        "SELECT v.id, c.name, v.record_id, v.version_number::bigint, v.change_type, \
                v.change_source, v.changed_by, v.changed_fields::text, \
                to_char(v.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         FROM record_version v JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND c.name = ANY($2) \
           AND ($3::uuid IS NULL OR v.record_id = $3) \
           AND ($4::uuid IS NULL OR v.changed_by = $4) \
           AND ($5::uuid IS NULL OR v.id = $5) \
           AND ($6::timestamptz IS NULL OR v.created_at >= $6::timestamptz) \
           AND ($7::timestamptz IS NULL OR v.created_at < $7::timestamptz) "
    };
}

const AUDIT_NEWEST: &str = concat!(
    audit_select!(),
    "AND ($8::timestamptz IS NULL OR (v.created_at, v.id) < ($8::timestamptz, $9::uuid)) \
     ORDER BY v.created_at DESC, v.id DESC LIMIT $10"
);
const AUDIT_AFTER: &str = concat!(
    audit_select!(),
    "AND (v.created_at, v.id) > ($8::timestamptz, $9::uuid) \
     ORDER BY v.created_at ASC, v.id ASC LIMIT $10"
);

/// One page of the setup audit trail (spec p2/19 R7, annex §4): the tenant's metadata versions
/// of `query.types`, newest first by `(created_at, id)`, one statement. The authorization is in
/// the statement (the type list), so nothing outside it is read, counted or paged. An
/// [`AuditPosition::After`] page reads the `limit` entries nearest above the position (oldest
/// first in the statement) and returns them newest first, like every page.
pub async fn audit(tx: &mut Tx<'_, '_>, query: &AuditQuery<'_>) -> Result<Vec<AuditEntry>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("history needs a tenant".into()))?
        .as_uuid();
    if query.types.is_empty() {
        return Ok(Vec::new());
    }
    let (sql, at, id, newer) = match query.position {
        None => (AUDIT_NEWEST, None, None, false),
        Some(AuditPosition::Before(at, id)) => (AUDIT_NEWEST, Some(at), Some(id), false),
        Some(AuditPosition::After(at, id)) => (AUDIT_AFTER, Some(at), Some(id), true),
    };
    let statement = sqlx::query_as::<_, AuditRow>(sql)
        .bind(tenant)
        .bind(query.types)
        .bind(query.record_id)
        .bind(query.actor)
        .bind(query.entry)
        .bind(query.since)
        .bind(query.until)
        .bind(at)
        .bind(id)
        .bind(query.limit);
    let mut rows: Vec<AuditRow> = on_conn!(tx, |conn| statement.fetch_all(conn).await)?;
    if newer {
        rows.reverse();
    }
    rows.into_iter()
        .map(
            |(id, collection, record_id, version, change_type, change_source, changed_by, changed, changed_at)| {
                Ok(AuditEntry {
                    id,
                    collection,
                    record_id,
                    version,
                    change_type,
                    change_source,
                    changed_by,
                    changed_fields: serde_json::from_str(&changed).map_err(|e| WriteError::Internal(e.to_string()))?,
                    changed_at,
                })
            },
        )
        .collect()
}
