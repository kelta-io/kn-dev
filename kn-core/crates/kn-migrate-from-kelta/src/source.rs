//! Source contract and census. Dynamic identifiers come only from the immutable schema contract
//! or verified catalog entries from the selected tenant's physical schema. Data values are bound.

mod export;
mod physical;
mod plan;
mod schema;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};

use crate::report::{Blocker, Census, Report, SourceEvidence, TableCensus};
use schema::{Ownership, Schema, identifier};

const HISTORY: &str = include_str!("../contracts/source-history-v227.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Release {
    tag: String,
    commit: String,
    version: String,
    fresh_history: Vec<Migration>,
    baseline_history: Vec<Migration>,
}

#[derive(Deserialize, Serialize, Eq, PartialEq)]
struct Migration {
    version: String,
    #[serde(rename = "type")]
    kind: String,
    script: String,
    checksum: Option<i32>,
    success: bool,
}

impl Release {
    pub(crate) fn supported(tag: &str) -> Result<Self, Blocker> {
        let release: Self = serde_json::from_str(HISTORY).map_err(|_| Blocker::new("SOURCE_CONTRACT_INVALID"))?;
        if release.tag != tag {
            return Err(Blocker::new("SOURCE_VERSION_UNSUPPORTED"));
        }
        Ok(release)
    }

    async fn history(&self, tx: &mut Transaction<'_, Postgres>) -> Result<SourceEvidence, Blocker> {
        let code = "SOURCE_HISTORY_MISMATCH";
        let rows = sqlx::query(
            "SELECT version, type, script, checksum, success FROM public.flyway_schema_history \
             ORDER BY installed_rank",
        )
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| Blocker::new(code))?;
        let mut installed = Vec::with_capacity(rows.len());
        for row in rows {
            installed.push(Migration {
                version: row.try_get("version").map_err(|_| Blocker::new(code))?,
                kind: row.try_get("type").map_err(|_| Blocker::new(code))?,
                script: row.try_get("script").map_err(|_| Blocker::new(code))?,
                checksum: row.try_get("checksum").map_err(|_| Blocker::new(code))?,
                success: row.try_get("success").map_err(|_| Blocker::new(code))?,
            });
        }
        let history_kind = if installed == self.fresh_history {
            "fresh-v1"
        } else if installed == self.baseline_history {
            "baseline-v92"
        } else {
            return Err(Blocker::new(code));
        };
        let encoded = serde_json::to_vec(&installed).map_err(|_| Blocker::new(code))?;
        Ok(SourceEvidence {
            tag: self.tag.clone(),
            commit: self.commit.clone(),
            history_kind,
            version: self.version.clone(),
            migration_count: installed.len(),
            history_digest: Sha256::digest(encoded)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }
}

impl Release {
    pub(crate) fn accepts_evidence(&self, tag: &str, commit: &str, digest: &str) -> bool {
        if self.tag != tag || self.commit != commit {
            return false;
        }
        [&self.fresh_history, &self.baseline_history].iter().any(|history| {
            serde_json::to_vec(history).ok().is_some_and(|encoded| {
                let expected: String = Sha256::digest(encoded)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                expected == digest
            })
        })
    }
}

pub(crate) use export::diagnostic;
#[cfg(feature = "configured-target")]
pub(crate) use export::{configured, hex};

pub(crate) async fn inspect(
    tx: &mut Transaction<'_, Postgres>,
    release: &Release,
    slug: &str,
    planning: bool,
    report: &mut Report,
) -> Result<(), Blocker> {
    report.source = Some(release.history(tx).await?);
    let schema = Schema::load()?;
    schema.verify(tx).await?;
    let tenant = select_tenant(tx, slug).await?;
    let mut census = Census {
        selected_tenant_count: 1,
        linked_sandbox_count: tenant.linked_sandbox_count,
        tables: Vec::new(),
    };
    for (name, definition) in &schema.0 {
        let selected_rows = if matches!(definition.ownership, Ownership::Platform) {
            0
        } else {
            let condition = schema.scope(name, "source_row", 0)?;
            let sql = format!(
                "SELECT count(*) FROM public.{} AS source_row WHERE {condition}",
                identifier(name),
            );
            sqlx::QueryBuilder::<Postgres>::new(sql)
                .build_query_scalar()
                .bind(&tenant.id)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| Blocker::table("SOURCE_CENSUS_FAILED", format!("public.{name}")))?
        };
        let classification = match (definition.classification.as_str(), selected_rows) {
            ("mapping-required", 0) => "known-unused",
            ("mapping-required", _) => "mapping-required",
            ("retired-rebuild", _) => "retired-rebuild",
            ("retired-ephemeral", _) => "retired-ephemeral",
            ("platform-excluded", _) => "platform-excluded",
            ("ownership-unresolved", _) => "ownership-unresolved",
            _ => return Err(Blocker::new("SOURCE_CONTRACT_INVALID")),
        };
        census.tables.push(TableCensus {
            table: format!("public.{name}"),
            selected_rows,
            classification,
        });
    }
    physical::inspect(tx, &tenant, &mut census).await?;
    report.census = Some(census);
    schema.check_references(tx, &tenant.id).await?;
    if planning {
        plan::validate(tx, &tenant.id, report).await?;
    }
    Ok(())
}

struct Tenant {
    id: String,
    slug: String,
    linked_sandbox_count: i64,
}

async fn select_tenant(tx: &mut Transaction<'_, Postgres>, slug: &str) -> Result<Tenant, Blocker> {
    if slug == "system" || slug == "default" || slug.is_empty() {
        return Err(Blocker::new("TENANT_NOT_ELIGIBLE"));
    }
    let rows = sqlx::query("SELECT id, slug, status, parent_tenant_id FROM public.tenant WHERE slug = $1")
        .bind(slug)
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| Blocker::new("SOURCE_CENSUS_FAILED"))?;
    let [row] = rows.as_slice() else {
        return Err(Blocker::new("TENANT_NOT_FOUND"));
    };
    let id: String = row.get("id");
    let status: String = row.get("status");
    let parent: Option<String> = row.get("parent_tenant_id");
    if id == "system" || id == "00000000-0000-0000-0000-000000000001" || status != "ACTIVE" || parent.is_some() {
        return Err(Blocker::new("TENANT_NOT_ELIGIBLE"));
    }
    let linked_sandbox_count = sqlx::query_scalar("SELECT count(*) FROM public.tenant WHERE parent_tenant_id = $1")
        .bind(&id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Blocker::new("SOURCE_CENSUS_FAILED"))?;
    Ok(Tenant {
        id,
        slug: row.get("slug"),
        linked_sandbox_count,
    })
}
