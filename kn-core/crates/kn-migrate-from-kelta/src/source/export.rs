//! Bounded source extraction for the synthetic diagnostic artifact. This is deliberately limited
//! to explicit core identity and metadata projections and verified physical collections. No
//! platform-wide table, peer tenant row, ephemeral token or external attachment is exported.

use std::collections::BTreeMap;
use std::path::Path;

use futures::TryStreamExt;
use kn_config::Secret;
use sqlx::{Postgres, Row, Transaction};

use super::{
    schema::{Schema, identifier},
    select_tenant,
};
use crate::artifact::{ArtifactDatasets, Export, PUBLIC_DATASETS, Snapshot};
#[cfg(feature = "configured-target")]
use crate::artifact::{CONFIGURED_DATASETS, Configured, SourceTable};
#[cfg(feature = "configured-target")]
use crate::mapping::{self, Mapping, Table};
use crate::report::{ArtifactEvidence, Blocker, Report};

const CODE: &str = "ARTIFACT_EXPORT_FAILED";

pub(crate) async fn diagnostic(
    tx: &mut Transaction<'_, Postgres>,
    slug: &str,
    report: &Report,
    path: &Path,
    key_path: &Path,
) -> Result<ArtifactEvidence, Blocker> {
    let tenant = select_tenant(tx, slug).await?;
    let census = report.census.as_ref().ok_or_else(|| Blocker::new(CODE))?;
    let source = report.source.as_ref().ok_or_else(|| Blocker::new(CODE))?;
    let schema = Schema::load()?;
    let mut expected_counts = BTreeMap::new();
    for table in &census.tables {
        if table
            .table
            .strip_prefix("public.")
            .is_some_and(|name| PUBLIC_DATASETS.contains(&name))
            || table.table.starts_with("physical.collection-")
        {
            expected_counts.insert(
                table.table.clone(),
                u64::try_from(table.selected_rows).map_err(|_| Blocker::new(CODE))?,
            );
        }
    }
    let snapshot = sqlx::query("SELECT pg_current_snapshot()::text AS marker,transaction_timestamp()::text AS time")
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Blocker::new(CODE))?;
    let snapshot = Snapshot {
        marker: snapshot.get("marker"),
        time: snapshot.get("time"),
    };
    // Bind each inspected physical table to its own tenant-scoped metadata ID in the
    // authenticated header, including collections with zero records. The source catalog
    // inspection and this re-listing share the same read-only snapshot.
    let tables: Vec<(String,String)> = sqlx::query_as(
        "SELECT c.relname::text,co.id FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
         JOIN public.collection co ON co.name=c.relname::text AND co.tenant_id=$2 AND co.system_collection IS DISTINCT FROM true \
         WHERE n.nspname=$1 AND c.relkind IN ('r','p') ORDER BY c.relname",
    )
    .bind(&tenant.slug).bind(&tenant.id).fetch_all(&mut **tx).await.map_err(|_|Blocker::new(CODE))?;
    let physical_collections = tables
        .iter()
        .enumerate()
        .map(|(ordinal, (_, id))| (format!("physical.collection-{}", ordinal + 1), id.clone()))
        .collect::<BTreeMap<_, _>>();
    if physical_collections.len()
        != expected_counts
            .keys()
            .filter(|k| k.starts_with("physical.collection-"))
            .count()
        || physical_collections
            .keys()
            .any(|key| !expected_counts.contains_key(key))
    {
        return Err(Blocker::new(CODE));
    }
    let mut export = Export::start(
        path,
        key_path,
        source,
        &tenant.slug,
        &tenant.id,
        snapshot,
        ArtifactDatasets {
            counts: expected_counts,
            physical_collections,
            configured: None,
        },
    )?;
    for &table in PUBLIC_DATASETS {
        // No OAuth session, signing material or external credential ciphertext takes part in this
        // synthetic artifact. No real source is accepted by this diagnostic operation.
        let sql = identity_selection(&schema, table)?;
        copy(tx, &mut export, &format!("public.{table}"), sql, &tenant.id).await?;
    }
    for (ordinal, (table, _)) in tables.iter().enumerate() {
        let label = format!("physical.collection-{}", ordinal + 1);
        let qualified = format!("{}.{}", identifier(&tenant.slug), identifier(table));
        let sql = format!(
            "SELECT r.id::text AS id,row_to_json(r)::text AS row_json FROM {qualified} r \
             WHERE $1::text IS NOT NULL ORDER BY r.id"
        );
        copy(tx, &mut export, &label, sql, &tenant.id).await?;
    }
    export.finish()
}

/// Exports what `mapping` imports, with the identity tables, for a configured target (kn-dev spec
/// p7/03). Every table of the census needs a disposition first (R6). Protected columns stay in
/// the source: the header counts the rows that have one (R17).
#[cfg(feature = "configured-target")]
pub(crate) async fn configured(
    tx: &mut Transaction<'_, Postgres>,
    slug: &str,
    report: &mut Report,
    mapping: &Mapping,
    path: &Path,
    key_path: &Path,
) -> Result<(), Blocker> {
    let failed = || Blocker::new(CODE);
    // The whole table is one statement; the snapshot's short limit is for the census.
    sqlx::query("SET LOCAL statement_timeout = '30min'")
        .execute(&mut **tx)
        .await
        .map_err(|_| failed())?;
    let tenant = select_tenant(tx, slug).await?;
    let schema = Schema::load()?;
    let physical: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
         JOIN public.collection co ON co.name=c.relname::text AND co.tenant_id=$2 AND co.system_collection IS DISTINCT FROM true \
         WHERE n.nspname=$1 AND c.relkind IN ('r','p') ORDER BY c.relname",
    )
    .bind(&tenant.slug)
    .bind(&tenant.id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| failed())?;
    let census = report.census.as_ref().ok_or_else(failed)?;
    let mut tables = Vec::new();
    for counted in &census.tables {
        let key = match counted.table.strip_prefix("physical.collection-") {
            Some(ordinal) => {
                let ordinal: usize = ordinal.parse().map_err(|_| failed())?;
                format!("collection:{}", physical.get(ordinal - 1).ok_or_else(failed)?)
            }
            None => counted.table.clone(),
        };
        tables.push(SourceTable {
            rows: u64::try_from(counted.selected_rows).map_err(|_| failed())?,
            label: counted.table.clone(),
            protected_rows: 0,
            exported: matches!(mapping.tables.get(&key), Some(Table::Import(_))),
            columns: BTreeMap::new(),
            key,
        });
    }
    check_dispositions(mapping, &tables, report)?;
    let source = report.source.as_ref().ok_or_else(failed)?;
    let mut selections = BTreeMap::new();
    for table in tables
        .iter_mut()
        .filter(|table| table.exported || table.key == "public.platform_user")
    {
        let (from, scope, columns) = match table.key.strip_prefix("collection:") {
            Some(name) => {
                let columns: Vec<(String, String)> = sqlx::query_as(
                    "SELECT a.attname::text, pg_catalog.format_type(a.atttypid,a.atttypmod) FROM pg_catalog.pg_attribute a \
                     JOIN pg_catalog.pg_class c ON c.oid=a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
                     WHERE n.nspname=$1 AND c.relname=$2 AND a.attnum>0 AND NOT a.attisdropped",
                )
                .bind(&tenant.slug)
                .bind(name)
                .fetch_all(&mut **tx)
                .await
                .map_err(|_| failed())?;
                let from = format!("{}.{}", identifier(&tenant.slug), identifier(name));
                (from, "$1::text IS NOT NULL".to_owned(), columns)
            }
            None => {
                let name = table.key.trim_start_matches("public.");
                let columns = schema.0.get(name).ok_or_else(failed)?.column_types();
                (
                    format!("public.{}", identifier(name)),
                    schema.scope(name, "r", 0)?,
                    columns,
                )
            }
        };
        let (hidden, kept): (Vec<_>, Vec<_>) = columns
            .into_iter()
            .partition(|(name, kind)| mapping::protected(&table.key, name) || mapping::encrypted(kind));
        if !table.exported {
            table.columns = kept.into_iter().collect();
            continue;
        }
        let (id, tie) = if kept.iter().any(|(name, _)| name == "id") {
            ("r.id::text".to_owned(), "r.id".to_owned())
        } else {
            // A row is then named by its primary key, as a JSON list of texts.
            let key: Vec<String> = sqlx::query_scalar(
                "SELECT a.attname::text FROM pg_catalog.pg_index i \
                 CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(num,ord) \
                 JOIN pg_catalog.pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.num \
                 WHERE i.indrelid=pg_catalog.to_regclass($1) AND i.indisprimary ORDER BY k.ord",
            )
            .bind(&from)
            .fetch_all(&mut **tx)
            .await
            .map_err(|_| failed())?;
            if key.is_empty() || key.iter().any(|name| !kept.iter().any(|(kept, _)| kept == name)) {
                return Err(Blocker::table("SOURCE_ID_MISSING", table.label.clone()));
            }
            let columns: Vec<String> = key.iter().map(|name| format!("r.{}", identifier(name))).collect();
            let texts: Vec<String> = columns.iter().map(|column| format!("{column}::text")).collect();
            (
                format!("json_build_array({})::text", texts.join(", ")),
                columns.join(", "),
            )
        };
        if !hidden.is_empty() {
            let any = hidden
                .iter()
                .map(|(name, _)| format!("r.{} IS NOT NULL", identifier(name)))
                .collect::<Vec<_>>()
                .join(" OR ");
            let sql = format!("SELECT count(*) FROM {from} r WHERE {scope} AND ({any})");
            let rows: i64 = sqlx::QueryBuilder::<Postgres>::new(sql)
                .build_query_scalar()
                .bind(&tenant.id)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| failed())?;
            table.protected_rows = u64::try_from(rows).map_err(|_| failed())?;
        }
        // Oldest first, so that most references name a row that is already written.
        let order = if kept.iter().any(|(name, _)| name == "created_at") {
            format!("r.created_at NULLS FIRST, {tie}")
        } else {
            tie
        };
        let list = kept
            .iter()
            .map(|(name, _)| format!("r.{}", identifier(name)))
            .collect::<Vec<_>>()
            .join(", ");
        selections.insert(
            table.key.clone(),
            format!(
                "SELECT {id} AS id, (SELECT row_to_json(v)::text FROM (SELECT {list}) v) AS row_json \
                 FROM {from} r WHERE {scope} ORDER BY {order}"
            ),
        );
        table.columns = kept.into_iter().collect();
    }
    let order = write_order(mapping);
    let fixed = CONFIGURED_DATASETS.iter().map(|name| format!("public.{name}"));
    let counts = tables
        .iter()
        .filter(|table| table.exported || fixed.clone().any(|name| name == table.key))
        .map(|table| (table.label.clone(), table.rows))
        .collect();
    let labels: BTreeMap<String, String> = tables
        .iter()
        .map(|table| (table.key.clone(), table.label.clone()))
        .collect();
    let snapshot = sqlx::query("SELECT pg_current_snapshot()::text AS marker,transaction_timestamp()::text AS time")
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| failed())?;
    let mut export = Export::start(
        path,
        key_path,
        source,
        &tenant.slug,
        &tenant.id,
        Snapshot {
            marker: snapshot.get("marker"),
            time: snapshot.get("time"),
        },
        ArtifactDatasets {
            counts,
            physical_collections: BTreeMap::new(),
            configured: Some(Configured {
                mapping_digest: hex(&mapping.digest),
                tables,
            }),
        },
    )?;
    for &table in CONFIGURED_DATASETS {
        let sql = identity_selection(&schema, table)?;
        copy(tx, &mut export, &format!("public.{table}"), sql, &tenant.id).await?;
    }
    for key in order {
        let (label, sql) = labels.get(key).zip(selections.remove(key)).ok_or_else(failed)?;
        copy(tx, &mut export, label, sql, &tenant.id).await?;
    }
    report.diagnostic_artifact = Some(export.finish()?);
    Ok(())
}

/// The tables to import, each after the tables its references name. A cycle starts at its first
/// name: those references wait for the link pass.
#[cfg(feature = "configured-target")]
fn write_order(mapping: &Mapping) -> Vec<&str> {
    let mut left: BTreeMap<&str, std::collections::BTreeSet<&str>> = mapping
        .imports()
        .map(|(key, import)| {
            let named = import
                .fields
                .values()
                .filter_map(|source| source.reference())
                .filter(|named| *named != key)
                .collect();
            (key, named)
        })
        .collect();
    let mut order = Vec::new();
    while let Some(first) = left.keys().next().copied() {
        let next = left
            .iter()
            .find(|(_, named)| !named.iter().any(|named| left.contains_key(named)))
            .map_or(first, |(key, _)| *key);
        left.remove(next);
        order.push(next);
    }
    order
}

/// R6: every table with rows has a disposition, and every disposition names a table of this
/// source. Files, identity and catalog rows are not imported as rows.
#[cfg(feature = "configured-target")]
fn check_dispositions(mapping: &Mapping, tables: &[SourceTable], report: &mut Report) -> Result<(), Blocker> {
    let mut refused = Vec::new();
    for table in tables {
        let identity = table
            .key
            .strip_prefix("public.")
            .is_some_and(|name| mapping::IDENTITY_TABLES.contains(&name));
        match mapping.tables.get(&table.key) {
            None if table.rows > 0 && !identity => {
                refused.push(Blocker::table("UNMAPPED_SOURCE", table.label.clone()));
            }
            Some(Table::Import(_)) if table.key == "public.profile" => {
                refused.push(Blocker::table("IDENTITY_TABLE_MAPPED", table.label.clone()));
            }
            Some(Table::Import(_)) if mapping::file_table(&table.key) => {
                refused.push(Blocker::table("FILE_BYTES_REQUIRED", table.label.clone()));
            }
            _ => {}
        }
    }
    if mapping
        .tables
        .keys()
        .any(|key| !tables.iter().any(|table| table.key == *key))
    {
        refused.push(Blocker::new("MAPPED_TABLE_MISSING"));
    }
    match refused.pop() {
        None => Ok(()),
        Some(last) => {
            for blocker in refused {
                report.block(blocker);
            }
            Err(last)
        }
    }
}

#[cfg(feature = "configured-target")]
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An identity table's rows for the identity mapper. One-time email and reset tokens stay out.
fn identity_selection(schema: &Schema, table: &str) -> Result<String, Blocker> {
    let projection = match table {
        "platform_user" => "to_jsonb(r) - ARRAY['email_verification_token','email_verification_expires_at']::text[]",
        "user_credential" => "to_jsonb(r) - ARRAY['reset_token','reset_token_expires_at']::text[]",
        _ => "to_jsonb(r)",
    };
    let condition = schema.scope(table, "r", 0)?;
    Ok(format!(
        "SELECT r.id::text AS id,({projection})::text AS row_json FROM public.{} r WHERE {condition} ORDER BY r.id",
        identifier(table)
    ))
}

async fn copy(
    tx: &mut Transaction<'_, Postgres>,
    export: &mut Export,
    dataset: &str,
    sql: String,
    tenant: &str,
) -> Result<(), Blocker> {
    let mut builder = sqlx::QueryBuilder::<Postgres>::new(sql);
    let mut rows = builder.build().bind(tenant).fetch(&mut **tx);
    while let Some(row) = rows.try_next().await.map_err(|_| Blocker::new(CODE))? {
        let id = Secret::new(row.try_get("id").map_err(|_| Blocker::new(CODE))?);
        let data = Secret::new(row.try_get("row_json").map_err(|_| Blocker::new(CODE))?);
        export.record(dataset, id, data)?;
    }
    Ok(())
}
