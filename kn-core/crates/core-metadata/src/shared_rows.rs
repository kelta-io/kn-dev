//! Package rows kept once for every tenant (kn-dev spec ops/tenant-provisioning Part A).
//!
//! A collection with `packageRows: shared` has a platform table `<table>_packaged`, which `migrate`
//! fills ([`publish`]), and a view `<table>_live`: a tenant's own rows, and each packaged row of an
//! installed package the tenant never touched. "Never touched" is the absence of a
//! `package_resource` row, so a new tenant writes nothing. The tenant's first edit or delete of such
//! a row copies it in ([`take_copy`]) and then runs as it does on any row; a provenance row without
//! a tenant row still means the tenant deleted it.

use std::collections::{BTreeMap, BTreeSet};

use core_model::{Collection, Package, SystemCollectionRegistry};
use kn_db::{Db, TenantId};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::error::WriteError;
use crate::history::{self, ChangeSource, CreatedVersion};
use crate::packaged::packaged_id;
use crate::provenance::content_hash;
use crate::store::{self, Record, Tx, on_conn, quote};

/// The label of [`publish`]'s transactions.
const PUBLISH: &str = "shared-package-rows";

/// The most rows one statement of [`publish`] writes.
const MAX_ROWS: usize = 1000;

/// One package's records of a shared collection, by natural key: the stored form and its hash.
fn wanted(collection: &Collection, package: &Package) -> Result<BTreeMap<String, (Record, String)>, WriteError> {
    let mut rows = BTreeMap::new();
    let Some(file) = package.records_of(collection.name()) else {
        return Ok(rows);
    };
    for record in &file.records {
        let key = core_model::registry::record_key(collection, record).ok_or_else(|| {
            WriteError::Internal(format!(
                "records/{}.json: a record without a natural key",
                collection.name()
            ))
        })?;
        let row = crate::loader::desired(collection, record);
        let hash = content_hash(collection, &row);
        rows.insert(key, (row, hash));
    }
    Ok(rows)
}

/// Writes every package's records of every shared collection to its platform table, one
/// transaction per collection and package. Only a row whose content changed is written, so an
/// up-to-date database gets no write.
///
/// # Errors
/// A database error, or a package record without a natural key.
pub async fn publish(db: &Db, registry: &SystemCollectionRegistry) -> Result<(), WriteError> {
    for collection in registry.collections().iter().filter(|c| c.shares_package_rows()) {
        for package in registry.content_packages() {
            let wanted = wanted(collection, package)?;
            let table = quote(&collection.packaged_table());
            let mut tx = db.begin_platform(PUBLISH).await?;
            let held: Vec<(String, String, String)> = QueryBuilder::<Postgres>::new(format!(
                "SELECT natural_key, content_hash, package_version FROM {table} WHERE package_key = "
            ))
            .push_bind(package.key())
            .push(" FOR UPDATE")
            .build_query_as()
            .fetch_all(tx.conn())
            .await?;
            let current: BTreeSet<&str> = held
                .iter()
                .filter(|(key, hash, _)| wanted.get(key).is_some_and(|(_, w)| w == hash))
                .map(|(key, ..)| key.as_str())
                .collect();
            let stale: Vec<String> = held
                .iter()
                .filter(|(key, ..)| !current.contains(key.as_str()))
                .map(|(key, ..)| key.clone())
                .collect();
            if !stale.is_empty() {
                QueryBuilder::<Postgres>::new(format!("DELETE FROM {table} WHERE package_key = "))
                    .push_bind(package.key())
                    .push(" AND natural_key = ANY(")
                    .push_bind(stale)
                    .push(")")
                    .build()
                    .execute(tx.conn())
                    .await?;
            }
            let new: Vec<(&String, &(Record, String))> = wanted
                .iter()
                .filter(|(key, _)| !current.contains(key.as_str()))
                .collect();
            for chunk in new.chunks(MAX_ROWS) {
                insert(&mut tx, collection, package, &table, chunk).await?;
            }
            tx.commit().await?;
        }
    }
    Ok(())
}

async fn insert(
    tx: &mut kn_db::PlatformTx<'_>,
    collection: &Collection,
    package: &Package,
    table: &str,
    rows: &[(&String, &(Record, String))],
) -> Result<(), WriteError> {
    let fields: Vec<_> = store::content_fields(collection).collect();
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "INSERT INTO {table} (id, package_key, package_version, natural_key, content_hash"
    ));
    for field in &fields {
        qb.push(", ").push(quote(&field.column));
    }
    qb.push(") VALUES ");
    for (place, (key, (record, hash))) in rows.iter().enumerate() {
        qb.push(if place == 0 { "(" } else { ", (" });
        qb.push_bind(packaged_id(collection.name(), key));
        qb.push(", ").push_bind(package.key().to_owned());
        qb.push(", ").push_bind(package.version.clone());
        qb.push(", ").push_bind((*key).clone());
        qb.push(", ").push_bind(hash.clone());
        for field in &fields {
            qb.push(", ");
            store::push_value(
                &mut qb,
                field,
                record.get(field.name()).unwrap_or(&serde_json::Value::Null),
            )?;
        }
        qb.push(")");
    }
    qb.build().persistent(false).execute(tx.conn()).await?;
    Ok(())
}

/// The tenant's first write of the shared package row `id` (A5): its provenance, the row and its
/// first version, in the write's own transaction. Nothing for any other row. Two first writes meet
/// on the provenance row's unique key: the second waits, then finds the first one's row.
///
/// # Errors
/// A database error, or a transaction with no tenant.
pub async fn take_copy(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<(), WriteError> {
    if !collection.shares_package_rows() {
        return Ok(());
    }
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a package row is copied into a tenant".into()))?
        .as_uuid();
    let packaged = quote(&collection.packaged_table());
    let mut qb = QueryBuilder::<Postgres>::new(
        "INSERT INTO package_resource (id, tenant_id, package_key, resource_type, natural_key, resource_id, \
                                       ownership, content_hash, package_version, updated_at) SELECT ",
    );
    qb.push_bind(Uuid::now_v7());
    qb.push(", tenant_id, package_key, ")
        .push_bind(collection.name().to_owned());
    qb.push(format!(
        ", natural_key, id, 'CREATED', content_hash, package_version, now() FROM {} WHERE tenant_id = ",
        quote(&collection.untouched_view())
    ));
    qb.push_bind(tenant).push(" AND id = ").push_bind(id);
    qb.push(" ON CONFLICT (tenant_id, package_key, resource_type, natural_key) DO NOTHING");
    let taken = on_conn!(tx, |conn| qb.build().execute(conn).await)?.rows_affected() == 1;
    if !taken {
        return Ok(());
    }
    let columns: Vec<String> = store::content_fields(collection).map(|f| quote(&f.column)).collect();
    let columns = columns.join(", ");
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "INSERT INTO {} (tenant_id, id, created_at, updated_at, {columns}) SELECT ",
        quote(collection.table())
    ));
    qb.push_bind(tenant);
    qb.push(format!(
        ", id, created_at, updated_at, {columns} FROM {packaged} WHERE id = "
    ));
    qb.push_bind(id);
    on_conn!(tx, |conn| qb.build().execute(conn).await)?;
    let row = store::find(tx, collection, id, true)
        .await?
        .ok_or_else(|| WriteError::Internal(format!("{}: a copied package row is missing", collection.name())))?;
    if history::tracked(collection) {
        let definition = history::collection_row_id(tx, collection.name())
            .await?
            .ok_or_else(|| {
                WriteError::Internal(format!(
                    "history: collection {} has no definition row",
                    collection.name()
                ))
            })?;
        let version = CreatedVersion {
            record_id: id,
            record: &row,
            changed_fields: history::created_fields(collection, &row),
        };
        history::write_created_versions(tx, collection, definition, &[version], None, ChangeSource::System).await?;
    }
    Ok(())
}

/// Before a create of `record`: takes the copy of the untouched package row that holds its natural
/// key, ignoring case, so the table's own unique index refuses the create as it refuses any
/// duplicate (A2). The refused create's transaction keeps nothing.
///
/// # Errors
/// A database error, or a transaction with no tenant.
pub(crate) async fn take_copy_of_key(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record: &Record,
) -> Result<(), WriteError> {
    if !collection.shares_package_rows() {
        return Ok(());
    }
    let (Some(tenant), Some(key)) = (tx.tenant(), core_model::registry::record_key(collection, record)) else {
        return Ok(());
    };
    let mut qb = QueryBuilder::<Postgres>::new(format!(
        "SELECT id FROM {} WHERE tenant_id = ",
        quote(&collection.untouched_view())
    ));
    qb.push_bind(tenant.as_uuid());
    qb.push(" AND lower(natural_key) = lower(").push_bind(key).push(")");
    let taken: Option<Uuid> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    match taken {
        Some(id) => take_copy(tx, collection, id).await,
        None => Ok(()),
    }
}

/// The rows of `collection` `package` created in `tenant` that anyone but the platform wrote (A8).
///
/// # Errors
/// A database error.
pub(crate) async fn edited(
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    package: &str,
    collection: &Collection,
) -> Result<BTreeSet<Uuid>, WriteError> {
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT DISTINCT v.record_id FROM package_resource r \
         JOIN record_version v ON v.tenant_id = r.tenant_id AND v.record_id = r.resource_id \
         WHERE r.tenant_id = $1 AND r.package_key = $2 AND r.resource_type = $3 AND v.change_source <> $4",
    )
    .bind(tenant.as_uuid())
    .bind(package)
    .bind(collection.name())
    .bind(ChangeSource::System.as_str());
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?.into_iter().collect())
}

/// Removes the copies `rows` (natural key, id) no one edited, with their provenance and versions
/// (A8): from now on the tenant reads the package's.
///
/// # Errors
/// A database error.
pub(crate) async fn drop_copies(
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    package: &str,
    collection: &Collection,
    rows: &[(String, Uuid)],
) -> Result<(), WriteError> {
    if rows.is_empty() {
        return Ok(());
    }
    let (keys, ids): (Vec<String>, Vec<Uuid>) = rows.iter().cloned().unzip();
    let query = sqlx::query("DELETE FROM record_version WHERE tenant_id = $1 AND record_id = ANY($2)")
        .bind(tenant.as_uuid())
        .bind(&ids);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    let mut qb = QueryBuilder::<Postgres>::new(format!("DELETE FROM {} WHERE tenant_id = ", quote(collection.table())));
    qb.push_bind(tenant.as_uuid())
        .push(" AND id = ANY(")
        .push_bind(ids)
        .push(")");
    on_conn!(tx, |conn| qb.build().execute(conn).await)?;
    let query = sqlx::query(
        "DELETE FROM package_resource \
         WHERE tenant_id = $1 AND package_key = $2 AND resource_type = $3 AND natural_key = ANY($4)",
    )
    .bind(tenant.as_uuid())
    .bind(package)
    .bind(collection.name())
    .bind(&keys);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}
