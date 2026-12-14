//! The `kn migrate` step `rich-text-ast` (kn-dev spec ops/ui-portability R31): a field whose
//! entry names a codec (`RICH_TEXT`, `rich-text`) is stored as a `jsonb` document; a column such
//! a field had before as `text` is converted, one [`TenantTx`] per tenant.
//!
//! Per tenant, every user collection's field (active or not) whose entry names a codec and whose
//! column is `text` gets a `jsonb` column beside it (DDL session), every row's value is turned into
//! its document by the codec ([`Codec::served`]: legacy HTML imported, a document's JSON kept) in
//! batches by id, and the new column then replaces the old ([`DdlOp::DropColumn`],
//! [`DdlOp::RenameColumn`]). The tenant commits as a whole: a crash leaves each tenant either
//! converted or as it was, and a rerun converts what is left and skips the rest (a `jsonb` column
//! has nothing to do). Rows are written as the app role under RLS, with no outbox row and no
//! history: the value a reader gets is the same before and after. Only counts are logged.
//!
//! A protected field's column is `bytea` ciphertext and is not converted here: its legacy values
//! are imported when read and stored as documents on their next write.

use std::time::Duration;

use core_catalogs::Codec;
use core_model::SystemCollectionRegistry;
use kn_db::migrate::Failures;
use kn_db::{ColumnType, Db, DdlOp, ExportGuardMode, TenantScope, TenantTx};
use serde_json::Value;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::definition;
use crate::engine::StorageError;

/// The step's name, on every report line.
pub const STEP: &str = "rich-text-ast";

/// Rows read and written per statement.
const BATCH: i64 = 500;

/// The name of the converted column while it is built. A field column of that name makes the
/// tenant fail (its `AddColumn` is refused) rather than be overwritten.
const BUILDING: &str = "kn_codec_building";

/// One converted column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Converted {
    /// The tenant.
    pub tenant: Uuid,
    /// The collection (its table).
    pub collection: String,
    /// The column.
    pub column: String,
    /// The rows that held a value.
    pub rows: u64,
}

/// The columns of `tx`'s tenant to convert: `(table, column, codec)`.
async fn pending(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
) -> Result<Vec<(String, String, Codec)>, StorageError> {
    let desired = definition::load_all(tx).await?;
    let mut session = tx.ddl(lock_timeout).await.map_err(|e| match e {
        kn_db::DbError::LockTimeout => StorageError::Busy,
        other => StorageError::Db(other),
    })?;
    let actual = session.catalog().await?;
    session.finish().await?;
    let mut out = Vec::new();
    for collection in &desired {
        let Some(table) = actual.tables.get(&collection.name) else {
            continue;
        };
        let catalog = collection.catalog(registry.catalog());
        for field in &collection.fields {
            let Some(codec) = catalog.get(&field.type_key).and_then(|entry| entry.codec) else {
                continue;
            };
            if field.attributes.encrypted || field.is_audit() {
                continue;
            }
            let text = table
                .column(&field.column)
                .is_some_and(|c| ColumnType::from_catalog(&c.data_type) == Some(ColumnType::Text));
            if text {
                out.push((collection.name.clone(), field.column.clone(), codec));
            }
        }
    }
    Ok(out)
}

fn quoted(column: &str) -> String {
    format!("\"{}\"", column.replace('"', "\"\""))
}

/// Converts one column of `tx`'s tenant; the rows that held a value.
async fn convert(
    tx: &mut TenantTx<'_>,
    table: &str,
    column: &str,
    codec: Codec,
    lock_timeout: Duration,
) -> Result<u64, StorageError> {
    let mut session = tx.ddl(lock_timeout).await?;
    session
        .apply(&DdlOp::AddColumn {
            table: table.to_owned(),
            column: BUILDING.to_owned(),
            column_type: ColumnType::Jsonb,
        })
        .await?;
    session.finish().await?;
    let qualified = tx.user_table(table)?.quoted();
    let (old, new) = (quoted(column), quoted(BUILDING));
    let tenant = tx.tenant().as_uuid();
    let mut after = Uuid::nil();
    let mut rows = 0_u64;
    loop {
        let mut read = QueryBuilder::new(format!(
            "SELECT t.\"id\", t.{old} FROM {qualified} AS t WHERE t.\"tenant_id\" = "
        ));
        read.push_bind(tenant);
        read.push(format!(" AND t.{old} IS NOT NULL AND t.\"id\" > "));
        read.push_bind(after);
        read.push(" ORDER BY t.\"id\" LIMIT ");
        read.push_bind(BATCH);
        let batch: Vec<(Uuid, String)> = read
            .build_query_as()
            .fetch_all(tx.conn())
            .await
            .map_err(kn_db::DbError::from)?;
        let Some((last, _)) = batch.last() else {
            break;
        };
        after = *last;
        rows += batch.len() as u64;
        let (ids, documents): (Vec<Uuid>, Vec<String>) = batch
            .into_iter()
            .map(|(id, stored)| (id, codec.served(&Value::String(stored)).to_string()))
            .unzip();
        let mut write = QueryBuilder::new(format!("UPDATE {qualified} AS t SET {new} = v.doc::jsonb FROM unnest("));
        write.push_bind(ids);
        write.push("::uuid[], ");
        write.push_bind(documents);
        write.push("::text[]) AS v(id, doc) WHERE t.\"tenant_id\" = ");
        write.push_bind(tenant);
        write.push(" AND t.\"id\" = v.id");
        write.build().execute(tx.conn()).await.map_err(kn_db::DbError::from)?;
    }
    let mut session = tx.ddl(lock_timeout).await?;
    session
        .apply(&DdlOp::DropColumn {
            table: table.to_owned(),
            column: column.to_owned(),
        })
        .await?;
    session
        .apply(&DdlOp::RenameColumn {
            table: table.to_owned(),
            column: BUILDING.to_owned(),
            to: column.to_owned(),
        })
        .await?;
    session.finish().await?;
    Ok(rows)
}

/// One tenant, in `tx`: every column to convert.
pub async fn convert_tenant(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
) -> Result<Vec<Converted>, StorageError> {
    let tenant = tx.tenant().as_uuid();
    let mut done = Vec::new();
    for (table, column, codec) in pending(tx, registry, lock_timeout).await? {
        let rows = convert(tx, &table, &column, codec, lock_timeout).await?;
        done.push(Converted {
            tenant,
            collection: table,
            column,
            rows,
        });
    }
    Ok(done)
}

/// The whole step: every tenant in `scopes`, one `TenantTx` each, committed alone. A tenant that
/// fails rolls back alone, and the step then fails. One report line per converted column goes to
/// `out`, then the summary.
pub async fn run(
    db: &Db,
    registry: &SystemCollectionRegistry,
    scopes: &[TenantScope],
    lock_timeout: Duration,
    out: &(dyn Fn(&str) + Send + Sync),
) -> Result<Vec<Converted>, Failures> {
    let mut converted = Vec::new();
    let mut failures = Failures::new();
    let (mut tenants_converted, mut current, mut failed) = (0_u64, 0_u64, 0_u64);
    for scope in scopes {
        let tenant = scope.id().as_uuid();
        let mut tx = db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-storage:codec_columns"))
            .await?;
        tx.export_write_guard(ExportGuardMode::RowExclusive).await?;
        match convert_tenant(&mut tx, registry, lock_timeout).await {
            Ok(done) => {
                tx.commit().await?;
                if done.is_empty() {
                    current += 1;
                } else {
                    tenants_converted += 1;
                }
                for column in &done {
                    tracing::info!(%tenant, rows = column.rows, "rich-text-ast converted a column");
                    out(&serde_json::json!({
                        "kind": "item",
                        "step": STEP,
                        "tenant": tenant.to_string(),
                        "collection": column.collection,
                        "object": format!("column {}", column.column),
                        "action": "UPDATE",
                        "rows": column.rows,
                    })
                    .to_string());
                }
                converted.extend(done);
            }
            Err(error) => {
                tracing::error!(%tenant, "rich-text-ast failed; the tenant is rolled back");
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%tenant, %error, "rollback after a failed rich-text-ast");
                }
                failed += 1;
                out(&serde_json::json!({
                    "kind": "item",
                    "step": STEP,
                    "tenant": tenant.to_string(),
                    "action": "FAILED",
                    "error": error.to_string(),
                })
                .to_string());
                failures.push(format!("tenant {tenant}: {error}"));
            }
        }
    }
    out(&serde_json::json!({
        "kind": "summary",
        "step": STEP,
        "actions": {"UPDATE": converted.len(), "FAILED": failed},
        "tenants": {"converted": tenants_converted, "current": current, "failed": failed},
    })
    .to_string());
    failures.into_result().map(|()| converted)
}
