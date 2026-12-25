//! Physical storage validation uses only the resolved tenant slug and its own collection/field
//! metadata. It never reads a peer tenant schema, guesses a global table name, or calls adapters.

use std::collections::BTreeMap;

use sqlx::{Postgres, Row, Transaction};

use super::{Tenant, schema::identifier};
use crate::report::{Blocker, Census, TableCensus};

const DRIFT: &str = "SOURCE_SCHEMA_DRIFT";

struct Collection {
    id: String,
    adapter: bool,
}

struct Column {
    data_type: String,
    must_exist: bool,
}

pub(super) async fn inspect(
    tx: &mut Transaction<'_, Postgres>,
    tenant: &Tenant,
    census: &mut Census,
) -> Result<(), Blocker> {
    let definitions = sqlx::query(
        "SELECT id, name, adapter_config IS NOT NULL AS adapter FROM public.collection \
         WHERE tenant_id = $1 AND system_collection IS DISTINCT FROM true",
    )
    .bind(&tenant.id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Blocker::new(DRIFT))?;
    let mut collections = BTreeMap::new();
    for row in definitions {
        let name: String = row.get("name");
        let collection = Collection {
            id: row.get("id"),
            adapter: row.get("adapter"),
        };
        if collections.insert(name, collection).is_some() {
            return Err(Blocker::new(DRIFT));
        }
    }
    let rows = sqlx::query(
        "SELECT c.relname::text AS name,c.relkind::text AS kind FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 \
         AND c.relkind IN ('r','p','f','m','v') ORDER BY c.relname",
    )
    .bind(&tenant.slug)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Blocker::new(DRIFT))?;
    for (ordinal, row) in rows.iter().enumerate() {
        let name: String = row.get("name");
        let kind: String = row.get("kind");
        let Some(collection) = collections.remove(&name) else {
            return Err(Blocker::new(DRIFT));
        };
        if collection.adapter || !matches!(kind.as_str(), "r" | "p") {
            return Err(Blocker::new(DRIFT));
        }
        let qualified = format!("{}.{}", identifier(&tenant.slug), identifier(&name));
        verify_columns(tx, tenant, &collection, &name).await?;
        verify_actor_references(tx, tenant, &qualified).await?;
        let sql = format!("SELECT count(*) FROM {qualified}");
        let selected_rows = sqlx::QueryBuilder::<Postgres>::new(sql)
            .build_query_scalar()
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| Blocker::new(DRIFT))?;
        // The aggregate report intentionally does not expose tenant schema or collection names.
        census.tables.push(TableCensus {
            table: format!("physical.collection-{}", ordinal + 1),
            selected_rows,
            classification: "mapping-required",
        });
    }
    if collections.values().any(|collection| !collection.adapter) {
        return Err(Blocker::new(DRIFT));
    }
    Ok(())
}

async fn verify_columns(
    tx: &mut Transaction<'_, Postgres>,
    tenant: &Tenant,
    collection: &Collection,
    table: &str,
) -> Result<(), Blocker> {
    let fields = sqlx::query(
        "SELECT name,column_name,type,active,field_type_config->>'dimension' AS dimension, \
         field_type_config->>'returnType' AS return_type FROM public.field WHERE collection_id=$1 AND tenant_id=$2",
    )
    .bind(&collection.id)
    .bind(&tenant.id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Blocker::new(DRIFT))?;
    let mut expected: BTreeMap<String, Column> = [
        ("id", "character varying(36)"),
        ("created_by", "character varying(36)"),
        ("updated_by", "character varying(36)"),
        ("created_at", "timestamp without time zone"),
        ("updated_at", "timestamp without time zone"),
        ("record_type_id", "character varying(36)"),
    ]
    .into_iter()
    .map(|(name, data_type)| {
        (
            name.to_owned(),
            Column {
                data_type: data_type.to_owned(),
                must_exist: true,
            },
        )
    })
    .collect();
    for field in fields {
        let kind: String = field.get("type");
        if kind == "ROLLUP_SUMMARY" {
            continue;
        }
        let name: String = field.get("name");
        let column = field
            .get::<Option<String>, _>("column_name")
            .unwrap_or_else(|| snake_case(&name));
        // Generated audit columns are defined by the legacy physical-table DDL, not by the
        // generic field type of a metadata catalog's display field.
        if expected.contains_key(&column) {
            if matches!(
                column.as_str(),
                "id" | "created_by" | "updated_by" | "created_at" | "updated_at" | "record_type_id"
            ) {
                continue;
            }
            return Err(Blocker::new(DRIFT));
        }
        let dimension: Option<String> = field.get("dimension");
        let return_type: Option<String> = field.get("return_type");
        let data_type = physical_type(&kind, dimension.as_deref(), return_type.as_deref())?;
        let active: bool = field.get("active");
        // Formula storage was retired by the reference runtime. An old formula column may still
        // exist after incremental migrations, but is never required as active stored data.
        let must_exist = active && kind != "FORMULA";
        let companion = match kind.as_str() {
            "CURRENCY" => Some(("_currency_code", "character varying(3)")),
            "GEOLOCATION" => Some(("_longitude", "double precision")),
            _ => None,
        };
        if let Some((suffix, data_type)) = companion
            && expected
                .insert(
                    format!("{column}{suffix}"),
                    Column {
                        data_type: data_type.to_owned(),
                        must_exist,
                    },
                )
                .is_some()
        {
            return Err(Blocker::new(DRIFT));
        }
        expected.insert(column, Column { data_type, must_exist });
    }
    let actual = sqlx::query(
        "SELECT a.attname::text AS name,pg_catalog.format_type(a.atttypid,a.atttypmod) AS data_type \
         FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relname=$2 \
         AND a.attnum > 0 AND NOT a.attisdropped",
    )
    .bind(&tenant.slug)
    .bind(table)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Blocker::new(DRIFT))?;
    for row in actual {
        let name: String = row.get("name");
        let data_type: String = row.get("data_type");
        let Some(column) = expected.remove(&name) else {
            return Err(Blocker::new(DRIFT));
        };
        if column.data_type != data_type {
            return Err(Blocker::new(DRIFT));
        }
    }
    if expected.values().any(|column| column.must_exist) {
        return Err(Blocker::new(DRIFT));
    }
    Ok(())
}

/// Physical data uses legacy audit/user and record-type ids, which may not have actual FKs.
/// A deleted/missing actor or the system actor is intentionally nullable on conversion. A
/// real existing actor belonging to a peer tenant is a scope violation. Record types must
/// belong to the same tenant; a missing or peer record-type id is always unresolved.
async fn verify_actor_references(
    tx: &mut Transaction<'_, Postgres>,
    tenant: &Tenant,
    qualified: &str,
) -> Result<(), Blocker> {
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM {qualified} AS r JOIN public.platform_user AS u \
         ON u.id IN (r.created_by,r.updated_by) WHERE u.tenant_id<>$1 AND u.tenant_id<>'system') \
         OR EXISTS (SELECT 1 FROM {qualified} AS r WHERE r.record_type_id IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM public.record_type t WHERE t.id=r.record_type_id AND t.tenant_id=$1))"
    );
    let mismatched: bool = sqlx::QueryBuilder::<Postgres>::new(sql)
        .build_query_scalar()
        .bind(&tenant.id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Blocker::new("SOURCE_CENSUS_FAILED"))?;
    if mismatched {
        return Err(Blocker::new("SOURCE_CROSS_TENANT_REFERENCE"));
    }
    Ok(())
}

/// Exact SQL storage types from the approved reference's CollectionTableDdl and
/// SchemaMigrationEngine, including the fixed-precision financial fields.
fn physical_type(kind: &str, dimension: Option<&str>, return_type: Option<&str>) -> Result<String, Blocker> {
    let data_type = match kind {
        "STRING" | "TEXT" | "RICH_TEXT" => "text",
        "INTEGER" => "integer",
        "LONG" => "bigint",
        "DOUBLE" | "GEOLOCATION" => "double precision",
        "BOOLEAN" => "boolean",
        "DATE" => "date",
        "DATETIME" => "timestamp without time zone",
        "JSON" | "ARRAY" => "jsonb",
        "REFERENCE" | "LOOKUP" | "MASTER_DETAIL" => "character varying(36)",
        "PICKLIST" | "EXTERNAL_ID" => "character varying(255)",
        "MULTI_PICKLIST" => "text[]",
        "CURRENCY" => "numeric(18,2)",
        "PERCENT" => "numeric(8,4)",
        "AUTO_NUMBER" => "character varying(100)",
        "PHONE" => "character varying(40)",
        "EMAIL" => "character varying(320)",
        "URL" => "character varying(2048)",
        "ENCRYPTED" => "bytea",
        "FORMULA" => match return_type.unwrap_or("TEXT").to_ascii_uppercase().as_str() {
            "NUMBER" => "numeric",
            "BOOLEAN" => "boolean",
            _ => "text",
        },
        "VECTOR" => {
            let dimension = dimension
                .unwrap_or("1536")
                .trim()
                .parse::<u16>()
                .map_err(|_| Blocker::new(DRIFT))?;
            if !(1..=16000).contains(&dimension) {
                return Err(Blocker::new(DRIFT));
            }
            return Ok(format!("public.vector({dimension})"));
        }
        _ => return Err(Blocker::new(DRIFT)),
    };
    Ok(data_type.to_owned())
}

fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut result = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        // Mirror the source's two replacements: lower→upper and acronym→word boundaries.
        if ch.is_ascii_uppercase() && index > 0 {
            let previous = chars[index - 1];
            let next_is_lower = chars.get(index + 1).is_some_and(char::is_ascii_lowercase);
            if previous.is_ascii_lowercase() || (previous.is_ascii_uppercase() && next_is_lower) {
                result.push('_');
            }
        }
        result.push(ch.to_ascii_lowercase());
    }
    result
}
