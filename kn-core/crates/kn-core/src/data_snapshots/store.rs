//! The only Rust that names `snapshot_spec`, `data_snapshot` and `data_snapshot_item` (kn-dev
//! spec p10/07 R1, R8, R12-R14, R27). Item values are written once; only `redact` clears one.

use core_metadata::snapshots::{Item, Kind};
use kn_db::TenantTx;
use serde_json::{Map, Value};
use sqlx::Row as _;
use uuid::Uuid;

/// A `snapshot-specs` row, as a capture reads it.
#[derive(Debug, Clone)]
pub(crate) struct SpecRow {
    pub(crate) name: String,
    pub(crate) version: Option<i32>,
    pub(crate) attributes: Map<String, Value>,
    pub(crate) permission: Option<String>,
    pub(crate) retain_days: Option<i32>,
    pub(crate) active: bool,
}

/// A `data_snapshot` row.
#[derive(Debug, Clone)]
pub(crate) struct Snap {
    pub(crate) id: Uuid,
    pub(crate) spec: String,
    pub(crate) spec_version: Option<i32>,
    pub(crate) label: Option<String>,
    pub(crate) parameters: Value,
    pub(crate) algorithm: String,
    pub(crate) digest: String,
    pub(crate) item_count: i32,
    pub(crate) byte_size: i32,
    pub(crate) captured_micros: i64,
    pub(crate) captured_by: Option<Uuid>,
    pub(crate) subject: Option<(String, Uuid)>,
    pub(crate) retain_micros: Option<i64>,
}

/// The columns of a snapshot row as `snap` reads them; a macro so a statement is one literal.
macro_rules! columns {
    () => {
        "id, spec, spec_version, label, parameters, algorithm, digest, item_count, byte_size, \
         (EXTRACT(EPOCH FROM captured_at) * 1000000)::bigint AS captured_micros, captured_by_id, \
         subject_collection, subject_id, (EXTRACT(EPOCH FROM retain_until) * 1000000)::bigint AS retain_micros"
    };
}

fn snap(row: &sqlx::postgres::PgRow) -> Result<Snap, sqlx::Error> {
    let collection: Option<String> = row.try_get("subject_collection")?;
    let id: Option<Uuid> = row.try_get("subject_id")?;
    Ok(Snap {
        id: row.try_get("id")?,
        spec: row.try_get("spec")?,
        spec_version: row.try_get("spec_version")?,
        label: row.try_get("label")?,
        parameters: row.try_get("parameters")?,
        algorithm: row.try_get("algorithm")?,
        digest: row.try_get("digest")?,
        item_count: row.try_get("item_count")?,
        byte_size: row.try_get("byte_size")?,
        captured_micros: row.try_get("captured_micros")?,
        captured_by: row.try_get("captured_by_id")?,
        subject: collection.zip(id),
        retain_micros: row.try_get("retain_micros")?,
    })
}

/// The spec named `name`.
pub(crate) async fn spec(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<SpecRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT s.name, s.params, s.settings, s.config, s.records, s.permission, s.retain_days, s.active, \
                (SELECT max(v.version_number) FROM record_version v \
                 JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
                 WHERE v.tenant_id = s.tenant_id AND v.record_id = s.id AND c.name = 'snapshot-specs') AS version \
         FROM snapshot_spec s WHERE s.tenant_id = $1 AND s.name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else { return Ok(None) };
    let mut attributes = Map::new();
    for name in ["params", "settings", "config", "records"] {
        attributes.insert(name.to_owned(), row.try_get::<Value, _>(name)?);
    }
    Ok(Some(SpecRow {
        name: row.try_get("name")?,
        version: row.try_get("version")?,
        attributes,
        permission: row.try_get("permission")?,
        retain_days: row.try_get("retain_days")?,
        active: row.try_get("active")?,
    }))
}

/// The tenant's snapshot lock: one capture's budget check and insert at a time (R29).
pub(crate) async fn lock_tenant(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('kn-data-snapshots:' || $1::text, 0))")
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The tenant's stored snapshot bytes, under the lock (R29).
pub(crate) async fn usage(tx: &mut TenantTx<'_>) -> Result<i64, sqlx::Error> {
    // RLS limits this to the caller's reach; the budget is the tenant's, so the sum runs as a
    // count of every row the lock holder can see, which a root capture sees whole.
    let bytes: Option<i64> =
        sqlx::query_scalar("SELECT SUM(byte_size)::bigint FROM data_snapshot WHERE tenant_id = $1")
            .bind(tx.tenant().as_uuid())
            .fetch_one(tx.conn())
            .await?;
    Ok(bytes.unwrap_or(0))
}

/// What a capture writes.
pub(crate) struct New<'a> {
    pub(crate) snap: &'a Snap,
    pub(crate) org_node: Uuid,
    pub(crate) items: &'a [Item],
    pub(crate) user: Uuid,
}

/// Writes the snapshot and its items (R8, R12).
pub(crate) async fn insert(tx: &mut TenantTx<'_>, new: &New<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let s = new.snap;
    sqlx::query(
        "INSERT INTO data_snapshot (id, tenant_id, org_node_id, spec, spec_version, label, parameters, algorithm, \
         digest, item_count, byte_size, captured_at, captured_by_id, subject_collection, subject_id, retain_until, \
         created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, to_timestamp($12::double precision / 1000000.0), $13, \
         $14, $15, to_timestamp($16::double precision / 1000000.0), $17, $17)",
    )
    .bind(s.id)
    .bind(tenant)
    .bind(new.org_node)
    .bind(&s.spec)
    .bind(s.spec_version)
    .bind(&s.label)
    .bind(&s.parameters)
    .bind(&s.algorithm)
    .bind(&s.digest)
    .bind(s.item_count)
    .bind(s.byte_size)
    .bind(s.captured_micros as f64)
    .bind(s.captured_by)
    .bind(s.subject.as_ref().map(|(c, _)| c.clone()))
    .bind(s.subject.as_ref().map(|(_, id)| *id))
    .bind(s.retain_micros.map(|m| m as f64))
    .bind(new.user)
    .execute(tx.conn())
    .await?;
    for (ordinal, item) in new.items.iter().enumerate() {
        let (collection, record) = match item.kind {
            Kind::Record => (
                item.key.get("collection").and_then(Value::as_str).map(str::to_owned),
                item.key
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(core_api::body::stored_uuid),
            ),
            _ => (None, None),
        };
        sqlx::query(
            "INSERT INTO data_snapshot_item (id, tenant_id, org_node_id, snapshot_id, ordinal, kind, item_key, \
             collection_name, record_id, version, value, fields_omitted, redacted, digest) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(new.org_node)
        .bind(s.id)
        .bind(i32::try_from(ordinal).unwrap_or(i32::MAX))
        .bind(item.kind.as_str())
        .bind(Value::Object(item.key.clone()))
        .bind(collection)
        .bind(record)
        .bind(item.version)
        .bind(&item.value)
        .bind(Value::from(item.fields_omitted.clone()))
        .bind(item.redacted)
        .bind(&item.digest)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// One snapshot by id, in the reader's reach.
pub(crate) async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Snap>, sqlx::Error> {
    let row = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM data_snapshot WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(snap).transpose()
}

/// A list's filters.
#[derive(Debug, Default)]
pub(crate) struct Filter {
    pub(crate) spec: Option<String>,
    pub(crate) digest: Option<String>,
    pub(crate) subject: Option<(String, Uuid)>,
    /// Only rows this user captured or that name a subject (a non-manager's candidates, R16).
    pub(crate) candidates_for: Option<Uuid>,
    /// Keyset: strictly older than `(micros, id)`.
    pub(crate) after: Option<(i64, Uuid)>,
}

/// Newest first (R15), at most `limit` rows.
pub(crate) async fn list(tx: &mut TenantTx<'_>, filter: &Filter, limit: i64) -> Result<Vec<Snap>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM data_snapshot WHERE tenant_id = $1 \
         AND ($2::text IS NULL OR spec = $2) \
         AND ($3::text IS NULL OR digest = $3) \
         AND ($4::text IS NULL OR (subject_collection = $4 AND subject_id = $5)) \
         AND ($6::uuid IS NULL OR captured_by_id = $6 OR subject_id IS NOT NULL) \
         AND ($7::bigint IS NULL OR (captured_at, id) < (to_timestamp($7::double precision / 1000000.0), $8)) \
         ORDER BY captured_at DESC, id DESC LIMIT $9"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(&filter.spec)
    .bind(&filter.digest)
    .bind(filter.subject.as_ref().map(|(c, _)| c.clone()))
    .bind(filter.subject.as_ref().map(|(_, id)| *id))
    .bind(filter.candidates_for)
    .bind(filter.after.map(|(m, _)| m))
    .bind(filter.after.map_or(Uuid::nil(), |(_, id)| id))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(snap).collect()
}

fn item(row: &sqlx::postgres::PgRow) -> Result<Item, sqlx::Error> {
    let kind: String = row.try_get("kind")?;
    let key: Value = row.try_get("item_key")?;
    let omitted: Value = row.try_get("fields_omitted")?;
    Ok(Item {
        kind: Kind::parse(&kind).unwrap_or(Kind::Record),
        key: key.as_object().cloned().unwrap_or_default(),
        version: row.try_get("version")?,
        value: row.try_get::<Option<Value>, _>("value")?.unwrap_or(Value::Null),
        fields_omitted: omitted
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        redacted: row.try_get("redacted")?,
        digest: row.try_get("digest")?,
    })
}

/// A snapshot's items in stored order, from `offset`, at most `limit`, optionally one kind or
/// collection (R15).
pub(crate) async fn items(
    tx: &mut TenantTx<'_>,
    snapshot: Uuid,
    kind: Option<&str>,
    collection: Option<&str>,
    offset: i64,
    limit: i64,
) -> Result<Vec<Item>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT kind, item_key, version, value, fields_omitted, redacted, digest FROM data_snapshot_item \
         WHERE tenant_id = $1 AND snapshot_id = $2 AND ($3::text IS NULL OR kind = $3) \
         AND ($4::text IS NULL OR collection_name = $4) ORDER BY ordinal OFFSET $5 LIMIT $6",
    )
    .bind(tx.tenant().as_uuid())
    .bind(snapshot)
    .bind(kind)
    .bind(collection)
    .bind(offset)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(item).collect()
}

/// Deletes a snapshot; its items go with it.
pub(crate) async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query("DELETE FROM data_snapshot WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .execute(tx.conn())
            .await?
            .rows_affected()
            > 0,
    )
}

/// Takes the value out of every record item of `(collection, record)` and keeps its key and
/// digest (R27). Returns the snapshots touched.
pub(crate) async fn redact(tx: &mut TenantTx<'_>, collection: &str, record: Uuid) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE data_snapshot_item SET value = NULL, fields_omitted = '[]'::jsonb, redacted = true \
         WHERE tenant_id = $1 AND kind = 'record' AND collection_name = $2 AND record_id = $3 AND NOT redacted",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .bind(record)
    .execute(tx.conn())
    .await?
    .rows_affected())
}

/// Ids of up to `limit` snapshots whose `retain_until` has passed (R20), oldest first.
pub(crate) async fn expired(tx: &mut TenantTx<'_>, limit: i64) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, spec FROM data_snapshot WHERE tenant_id = $1 AND retain_until IS NOT NULL AND retain_until <= now() \
         ORDER BY retain_until, id LIMIT $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("id")?, r.try_get("spec")?)))
        .collect()
}

/// The instant of the transaction (`now()` is its start): what `capturedAt` means (R10).
pub(crate) async fn transaction_micros(tx: &mut TenantTx<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT (EXTRACT(EPOCH FROM now()) * 1000000)::bigint")
        .fetch_one(tx.conn())
        .await
}

/// Whether a `LOOKUP` column of any other table references the snapshot (R21, R26). A user
/// collection's lookup to this table is a foreign key `ON DELETE SET NULL`, which would clear the
/// reference silently, so a delete asks first. Rows outside the transaction's reach cannot be
/// seen, which is why the retention job runs at the root.
pub(crate) async fn held(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT kn_data_snapshot_held($1)")
        .bind(id)
        .fetch_one(tx.conn())
        .await
}

/// The configuration pin a calculation run hands its function (kn-dev spec p10/06 R9, R11):
/// `{snapshot, digest, items: [{kind, key, value}]}`, a snapshot's items in stored order.
pub(crate) async fn pinned_document(tx: &mut TenantTx<'_>, snapshot: Uuid) -> Result<Value, sqlx::Error> {
    let digest: Option<String> =
        sqlx::query_scalar("SELECT digest FROM data_snapshot WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(snapshot)
            .fetch_optional(tx.conn())
            .await?;
    let items = items(tx, snapshot, None, None, 0, 5000).await?;
    Ok(serde_json::json!({
        "snapshot": snapshot.to_string(),
        "digest": digest,
        "items": items
            .iter()
            .map(|i| serde_json::json!({"kind": i.kind.as_str(), "key": i.key, "value": i.value}))
            .collect::<Vec<_>>(),
    }))
}
