//! What the health job reads (kn-dev spec p10/17 R35, R36, R38): the drift of a published schema
//! against its stored contract, the age of the newest change of its tables, and the catalog
//! self-check against the schemas the tenant's records expect. Every function runs in the
//! caller's transaction; the health job (`kn_core::analytics::health`) decides what to do.

use core_metadata::WriteError;
use kn_db::analytics::{ExpectedSchema, platform_catalog_check};
use kn_db::{Db, TenantTx};
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::apply::{self, GrantRow, Item};

/// A published schema compared with the contract stored at its apply (R36).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Drift {
    /// The schema is as stored.
    None,
    /// A view that is not the contract's is in the schema (never dropped: reported).
    OrphanObject,
    /// A view has other columns than the contract lists.
    DefinitionChanged,
    /// A view of the contract (or the whole schema) is missing.
    MissingView,
    /// A column is forced to null after a reclassification (R31): set by the apply.
    BlockedColumn,
}

impl Drift {
    /// Every kind, for the gauge.
    pub const ALL: [Drift; 5] = [
        Drift::None,
        Drift::MissingView,
        Drift::DefinitionChanged,
        Drift::OrphanObject,
        Drift::BlockedColumn,
    ];

    /// The stored and reported value.
    pub fn as_str(self) -> &'static str {
        match self {
            Drift::None => "NONE",
            Drift::MissingView => "MISSING_VIEW",
            Drift::DefinitionChanged => "DEFINITION_CHANGED",
            Drift::OrphanObject => "ORPHAN_OBJECT",
            Drift::BlockedColumn => "BLOCKED_COLUMN",
        }
    }

    /// The kind of a stored value.
    pub fn parse(value: &str) -> Drift {
        Drift::ALL
            .into_iter()
            .find(|d| d.as_str() == value)
            .unwrap_or(Drift::None)
    }

    /// Whether the apply can repair it (a re-render never drops an object it does not know).
    pub fn repairable(self) -> bool {
        matches!(self, Drift::MissingView | Drift::DefinitionChanged)
    }
}

/// The views every published schema carries beside the contract's.
const META_VIEWS: [&str; 3] = ["_meta", "_columns", "_schema_changes"];

fn sql(e: sqlx::Error) -> WriteError {
    WriteError::Database(e)
}

/// The structural drift of `item`'s published schemas (R36): `MISSING_VIEW` before
/// `DEFINITION_CHANGED` before `ORPHAN_OBJECT`; `None` when the schemas match the contract (or
/// nothing was applied). A `BLOCKED_COLUMN` is the apply's to set and is not looked for here.
pub async fn detect(tx: &mut TenantTx<'_>, item: &Item, grants: &[GrantRow]) -> Result<Drift, WriteError> {
    let Some(contract) = apply::previous_contract(tx, &item.name, item.version).await? else {
        return Ok(Drift::None);
    };
    let mut found = Drift::None;
    for (schema, _) in apply::schemas_of(tx, &item.name, item.version, grants)? {
        let present: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_class c WHERE c.relnamespace = to_regnamespace($1) AND c.relkind = 'v'",
        )
        .bind(schema.as_str())
        .fetch_all(tx.conn())
        .await
        .map_err(sql)?;
        let mut expected: Vec<&str> = contract.views.iter().map(|v| v.name.as_str()).collect();
        expected.extend(META_VIEWS);
        if expected.iter().any(|name| !present.iter().any(|p| p == name)) {
            return Ok(Drift::MissingView);
        }
        for view in &contract.views {
            let columns: Vec<String> = sqlx::query_scalar(
                "SELECT a.attname::text FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
                 WHERE c.relnamespace = to_regnamespace($1) AND c.relname = $2 \
                 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            )
            .bind(schema.as_str())
            .bind(&view.name)
            .fetch_all(tx.conn())
            .await
            .map_err(sql)?;
            let mut wanted: Vec<&str> = view.columns.iter().map(|c| c.name.as_str()).collect();
            wanted.extend(["_deleted", "_change_kind"]);
            if columns.iter().map(String::as_str).ne(wanted) {
                found = found.max(Drift::DefinitionChanged);
            }
        }
        if present.iter().any(|p| !expected.contains(&p.as_str())) {
            found = found.max(Drift::OrphanObject);
        }
    }
    Ok(found)
}

/// When the newest change of `item`'s views happened, as Unix seconds, from the base tables (and the
/// tombstones of their collections) in the tenant's transaction, never from a reader's session
/// (R35); `None` when the views have no row at all. Plans the declaration to find the tables.
pub async fn newest_change(
    tx: &mut TenantTx<'_>,
    registry: &core_model::SystemCollectionRegistry,
    limits: &apply::Limits,
    item: &Item,
) -> Result<Option<f64>, WriteError> {
    let previous = apply::previous_contract(tx, &item.name, item.version).await?;
    let Ok((_, planned)) = apply::plan_item(tx, registry, item, limits, previous.as_ref()).await else {
        return Ok(None);
    };
    let tenant = tx.tenant().as_uuid();
    let mut newest: Option<f64> = None;
    let mut keep = |at: Option<f64>| {
        if let Some(at) = at {
            newest = Some(newest.map_or(at, |n| n.max(at)));
        }
    };
    for view in &planned.views {
        let table = if view.public {
            format!("public.\"{}\"", view.table.replace('"', "\"\""))
        } else {
            tx.user_table(&view.table)
                .map_err(|e| WriteError::Internal(e.to_string()))?
                .quoted()
        };
        let mut query = QueryBuilder::new(format!(
            "SELECT extract(epoch FROM max(updated_at))::float8 FROM {table} WHERE tenant_id = "
        ));
        query.push_bind(tenant);
        let at: Option<f64> = query.build_query_scalar().fetch_one(tx.conn()).await.map_err(sql)?;
        keep(at);
        let at: Option<f64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM max(deleted_at))::float8 FROM record_tombstone WHERE collection = $1",
        )
        .bind(&view.collection)
        .fetch_one(tx.conn())
        .await
        .map_err(sql)?;
        keep(at);
    }
    Ok(newest)
}

/// Whether `problem` (one line of the catalog check) names `schema`.
fn names(problem: &str, schema: &str) -> bool {
    problem
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word == schema)
}

/// The catalog self-check (R38) for the declarations `items` of the transaction's tenant: the
/// problems the platform-wide check finds in this tenant's schemas, as `(schema, problem)`.
/// The expected set holds this tenant's schemas and every other tenant's main one (so a view that
/// carries another tenant's literal is found); a problem about a schema that is not this tenant's
/// is not this tenant's to act on and is left out.
pub async fn catalog_problems(
    db: &Db,
    tx: &mut TenantTx<'_>,
    items: &[Item],
    grants: &[GrantRow],
) -> Result<Vec<(String, String)>, WriteError> {
    let tenant = tx.tenant();
    let mut mine: Vec<String> = Vec::new();
    for item in items {
        for (schema, _) in apply::schemas_of(tx, &item.name, item.version, grants)? {
            mine.push(schema.as_str().to_owned());
        }
    }
    let mut expected: Vec<ExpectedSchema> = mine
        .iter()
        .map(|schema| ExpectedSchema {
            schema: schema.clone(),
            tenant,
        })
        .collect();
    let mut platform = db
        .begin_platform_read("analytics: catalog self-check")
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    let others: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT schema_name, tenant_id FROM analytics_schema_applied WHERE tenant_id <> $1")
            .bind(tenant.as_uuid())
            .fetch_all(platform.conn())
            .await
            .map_err(sql)?;
    for (schema, other) in others {
        if let Ok(other) = kn_db::TenantId::from_uuid(other) {
            expected.push(ExpectedSchema { schema, tenant: other });
        }
    }
    let problems = platform_catalog_check(&mut platform, &expected).await.map_err(sql)?;
    platform
        .rollback()
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    Ok(problems
        .into_iter()
        .filter_map(|problem| {
            let schema = mine.iter().find(|schema| names(&problem, schema))?;
            Some((schema.clone(), problem))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_names_whole_schema_words() {
        assert!(names("an_a__x_v1.gadgets is not a view", "an_a__x_v1"));
        assert!(names("schema an_a__x_v1: USAGE is granted to PUBLIC", "an_a__x_v1"));
        assert!(!names("the schema an_a__x_v10 is owned by x", "an_a__x_v1"));
    }

    #[test]
    fn drift_round_trips_and_orders_by_severity() {
        for drift in Drift::ALL {
            assert_eq!(Drift::parse(drift.as_str()), drift);
        }
        assert!(Drift::MissingView > Drift::DefinitionChanged);
        assert!(Drift::DefinitionChanged > Drift::OrphanObject);
        assert!(Drift::repairable(Drift::MissingView) && !Drift::repairable(Drift::OrphanObject));
    }
}
