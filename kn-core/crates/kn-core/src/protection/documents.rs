//! `kn-core protection` on the sealed form documents (kn-dev spec p6/17 R31) and kept report results (p11/02 R28): every column sealed
//! under a tenant's `documents` DEK. `status` counts the rows per key id, `rewrap` seals each row
//! off the current key again without touching `updated_at`, and the counts guard a key's
//! destruction ([`super::keys_in_use`]). Output holds ids and counts, never a value.

use std::collections::BTreeMap;
use std::io::Write;

use core_protection::{DocumentSlot, FieldKeys, Owner, PURPOSE_DOCUMENTS, RewrapFailure};
use core_tenancy::registry::Tenant;
use kn_db::Db;
use kn_service::BoxError;
use uuid::Uuid;

use super::vault::VaultStatusLine;

/// The lines' `scope`.
pub const SCOPE: &str = "documents";

/// Every sealed column: its table and its name, which are the slot's table and part.
pub const COLUMNS: [(&str, &str); 10] = [
    ("form_document", "answers"),
    ("form_review", "content"),
    ("form_review", "pdf"),
    ("form_evidence", "evidence"),
    ("document_content", "sealed"),
    ("report_run_result", "result"),
    ("report_draft", "content"),
    ("report_summary", "content"),
    ("report_file", "content"),
    ("report_delivery_part", "content"),
];

/// The binding's label.
const LABEL: &str = "kn-core:protection/documents";

/// `status`'s documents lines of the tenants `slug` selects.
pub async fn status_lines(db: &Db, keys: &FieldKeys, slug: Option<&str>) -> Result<Vec<VaultStatusLine>, BoxError> {
    let mut lines = Vec::new();
    for tenant in super::tenants(db, slug).await? {
        let mut counts: BTreeMap<String, i64> = BTreeMap::new();
        let mut tx = db
            .begin_tenant_read(&tenant.scope(), kn_db::NodeBinding::root(LABEL))
            .await?;
        for (table, column) in COLUMNS {
            let found: Vec<(String, i64)> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT encode(substring({column} {}), 'hex'), count(*) FROM {table} \
                 WHERE tenant_id = $1 AND {column} IS NOT NULL GROUP BY 1",
                super::KID_SQL
            ))
            .build_query_as()
            .bind(tenant.id.as_uuid())
            .fetch_all(tx.conn())
            .await?;
            for (key, rows) in found {
                *counts.entry(key).or_insert(0) += rows;
            }
        }
        tx.rollback().await?;
        for (key_id, rows) in counts {
            let known = match super::vault::parse_dek(&key_id) {
                Some(id) => keys.is_known(Owner::Tenant(tenant.id.as_uuid()), id).await,
                None => false,
            };
            lines.push(VaultStatusLine {
                scope: SCOPE,
                tenant_id: Some(tenant.id.as_uuid()),
                purpose: None,
                key_id,
                known,
                rows,
            });
        }
    }
    Ok(lines)
}

/// `rewrap` of one tenant's sealed columns: the rows still off the current key afterwards. A
/// tenant that never sealed a form makes no key.
pub async fn rewrap(
    db: &Db,
    keys: &FieldKeys,
    tenant: &Tenant,
    limit: i64,
    out: &mut impl Write,
) -> Result<i64, BoxError> {
    if status_lines(db, keys, Some(&tenant.slug)).await?.is_empty() {
        return Ok(0);
    }
    let id = tenant.id.as_uuid();
    let owner = Owner::Tenant(id);
    let current = keys
        .current_dek(owner, PURPOSE_DOCUMENTS)
        .await
        .map_err(|e| format!("no documents key: {e:?}"))?;
    keys.ensure_owner(owner).await.map_err(|e| format!("{e:?}"))?;
    let mut remaining = 0;
    for (table, column) in COLUMNS {
        let mut after = Uuid::nil();
        loop {
            let mut tx = db
                .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root(LABEL))
                .await?;
            // Bounded in rows; a page of PDFs is at most this many of the document size limit.
            let batch = limit.min(50);
            let rows: Vec<(Uuid, Vec<u8>)> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT id, {column} FROM {table} WHERE tenant_id = $1 AND id > $2 AND {column} IS NOT NULL \
                 AND substring({column} {}) <> $3 ORDER BY id LIMIT $4 FOR UPDATE SKIP LOCKED",
                super::KID_SQL
            ))
            .build_query_as()
            .bind(id)
            .bind(after)
            .bind(current.bytes().to_vec())
            .bind(batch)
            .fetch_all(tx.conn())
            .await?;
            let full = i64::try_from(rows.len()).is_ok_and(|n| n >= batch);
            for (row, envelope) in rows {
                after = row;
                let slot = DocumentSlot {
                    tenant: id,
                    table,
                    row,
                    part: column,
                };
                match keys.document_rewrap(&slot, &envelope) {
                    Ok(sealed) => {
                        sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                            "UPDATE {table} SET {column} = $3 WHERE tenant_id = $1 AND id = $2"
                        ))
                        .build()
                        .bind(id)
                        .bind(row)
                        .bind(sealed)
                        .execute(tx.conn())
                        .await?;
                    }
                    Err(RewrapFailure::Open(failure)) => writeln!(
                        out,
                        "unreadable: documents tenant {id} table {table} row {row} part {column} reason {}",
                        failure.reason()
                    )?,
                    Err(RewrapFailure::Seal(failure)) => return Err(failure.to_string().into()),
                }
            }
            if !full {
                let left: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "SELECT count(*) FROM {table} WHERE tenant_id = $1 AND {column} IS NOT NULL \
                     AND substring({column} {}) <> $2",
                    super::KID_SQL
                ))
                .build_query_scalar()
                .bind(id)
                .bind(current.bytes().to_vec())
                .fetch_one(tx.conn())
                .await?;
                remaining += left;
                tx.commit().await?;
                break;
            }
            tx.commit().await?;
        }
    }
    Ok(remaining)
}
