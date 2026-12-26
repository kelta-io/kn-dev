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
        },
    )?;
    for &table in PUBLIC_DATASETS {
        // These projections explicitly exclude legacy one-time email/password-reset tokens. Raw
        // OAuth sessions, signing material and external credential ciphertext never participate
        // in this synthetic artifact. No real source is accepted by this diagnostic operation.
        let projection = match table {
            "platform_user" => {
                "to_jsonb(r) - ARRAY['email_verification_token','email_verification_expires_at']::text[]"
            }
            "user_credential" => "to_jsonb(r) - ARRAY['reset_token','reset_token_expires_at']::text[]",
            _ => "to_jsonb(r)",
        };
        let condition = schema.scope(table, "r", 0)?;
        let sql = format!(
            "SELECT r.id::text AS id,({projection})::text AS row_json FROM public.{} r WHERE {condition} ORDER BY r.id",
            identifier(table)
        );
        let mut builder = sqlx::QueryBuilder::<Postgres>::new(sql);
        let mut rows = builder.build().bind(&tenant.id).fetch(&mut **tx);
        while let Some(row) = rows.try_next().await.map_err(|_| Blocker::new(CODE))? {
            let id = Secret::new(row.try_get("id").map_err(|_| Blocker::new(CODE))?);
            let data = Secret::new(row.try_get("row_json").map_err(|_| Blocker::new(CODE))?);
            export.record(&format!("public.{table}"), id, data)?;
        }
    }
    for (ordinal, (table, _)) in tables.iter().enumerate() {
        let label = format!("physical.collection-{}", ordinal + 1);
        let qualified = format!("{}.{}", identifier(&tenant.slug), identifier(table));
        let sql = format!("SELECT r.id::text AS id,row_to_json(r)::text AS row_json FROM {qualified} r ORDER BY r.id");
        let mut builder = sqlx::QueryBuilder::<Postgres>::new(sql);
        let mut rows = builder.build().fetch(&mut **tx);
        while let Some(row) = rows.try_next().await.map_err(|_| Blocker::new(CODE))? {
            let id = Secret::new(row.try_get("id").map_err(|_| Blocker::new(CODE))?);
            let data = Secret::new(row.try_get("row_json").map_err(|_| Blocker::new(CODE))?);
            export.record(&label, id, data)?;
        }
    }
    export.finish()
}
