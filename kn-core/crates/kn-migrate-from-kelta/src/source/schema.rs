use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Row, Transaction};

use crate::report::Blocker;

const SCHEMA: &str = include_str!("../../contracts/source-schema-v227.json");

type Column = (String, String, bool, String, String);

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub(super) enum Ownership {
    Tenant,
    Direct,
    Parent { column: String, table: String },
    Platform,
    ConnectedClient,
    ConnectedClientChild,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ForeignKey {
    name: String,
    columns: Vec<String>,
    referenced_schema: String,
    referenced_table: String,
    referenced_columns: Vec<String>,
    on_delete: String,
    on_update: String,
    #[serde(rename = "match")]
    match_type: String,
    deferrable: bool,
    initially_deferred: bool,
    validated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Table {
    kind: String,
    pub(super) ownership: Ownership,
    pub(super) classification: String,
    columns: Vec<Column>,
    foreign_keys: Vec<ForeignKey>,
}

pub(super) struct Schema(pub(super) BTreeMap<String, Table>);

/// SQL identifiers are quoted even when obtained from the checked catalog. Identifiers are
/// never interpolated from a user-provided selector.
pub(super) fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Table {
    /// Each column's name and SQL type.
    #[cfg(feature = "configured-target")]
    pub(super) fn column_types(&self) -> Vec<(String, String)> {
        self.columns
            .iter()
            .map(|(name, kind, ..)| (name.clone(), kind.clone()))
            .collect()
    }
}

impl Schema {
    pub(super) fn load() -> Result<Self, Blocker> {
        let tables: BTreeMap<String, Table> =
            serde_json::from_str(SCHEMA).map_err(|_| Blocker::new("SOURCE_CONTRACT_INVALID"))?;
        Ok(Self(tables))
    }

    /// Compare the full public table and column catalogs, not just the installed Flyway version.
    /// Compare constraint definitions too, so an FK removal cannot hide a scope violation.
    pub(super) async fn verify(&self, tx: &mut Transaction<'_, Postgres>) -> Result<(), Blocker> {
        let code = "SOURCE_SCHEMA_DRIFT";
        let tables = sqlx::query(
            "SELECT c.relname::text AS name,c.relkind::text AS kind FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
             WHERE n.nspname='public' AND c.relkind IN ('r','p','f') ORDER BY c.relname",
        )
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| Blocker::new(code))?;
        let actual: BTreeMap<String, String> = tables
            .into_iter()
            .map(|row| (row.get("name"), row.get("kind")))
            .collect();
        let expected: BTreeMap<String, String> = self
            .0
            .iter()
            .map(|(name, table)| (name.clone(), table.kind.clone()))
            .collect();
        if actual != expected {
            return Err(Blocker::new(code));
        }

        let columns = sqlx::query(
            "SELECT c.relname::text AS table_name, a.attname::text AS column_name, \
             pg_catalog.format_type(a.atttypid,a.atttypmod) AS type, NOT a.attnotnull AS nullable, \
             a.attidentity::text AS identity, a.attgenerated::text AS generated \
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
             JOIN pg_catalog.pg_attribute a ON a.attrelid=c.oid \
             WHERE n.nspname='public' AND c.relkind IN ('r','p') AND a.attnum>0 AND NOT a.attisdropped \
             ORDER BY c.relname,a.attname",
        )
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| Blocker::new(code))?;
        let mut actual: BTreeMap<String, Vec<Column>> = BTreeMap::new();
        for row in columns {
            actual.entry(row.get("table_name")).or_default().push((
                row.get("column_name"),
                row.get("type"),
                row.get("nullable"),
                row.get("identity"),
                row.get("generated"),
            ));
        }
        for (name, table) in &self.0 {
            let Some(columns) = actual.get_mut(name) else {
                return Err(Blocker::new(code));
            };
            columns.sort();
            if *columns != table.columns {
                return Err(Blocker::table(code, format!("public.{name}")));
            }
        }

        let foreign_keys = sqlx::query(
            "SELECT c.relname::text AS table_name, k.conname::text AS name, \
             ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY AS x(num,ord) \
                 JOIN pg_catalog.pg_attribute a ON a.attrelid=k.conrelid AND a.attnum=x.num ORDER BY x.ord) AS columns, \
             pn.nspname::text AS referenced_schema, p.relname::text AS referenced_table, \
             ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY AS x(num,ord) \
                 JOIN pg_catalog.pg_attribute a ON a.attrelid=k.confrelid AND a.attnum=x.num ORDER BY x.ord) AS referenced_columns, \
             k.confdeltype::text AS on_delete,k.confupdtype::text AS on_update,k.confmatchtype::text AS match_type, \
             k.condeferrable AS deferrable,k.condeferred AS initially_deferred,k.convalidated AS validated \
             FROM pg_catalog.pg_constraint k JOIN pg_catalog.pg_class c ON c.oid=k.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
             JOIN pg_catalog.pg_class p ON p.oid=k.confrelid \
             JOIN pg_catalog.pg_namespace pn ON pn.oid=p.relnamespace \
             WHERE n.nspname='public' AND k.contype='f' ORDER BY c.relname,k.conname",
        ).fetch_all(&mut **tx).await.map_err(|_| Blocker::new(code))?;
        let mut actual: BTreeMap<String, Vec<ForeignKey>> = BTreeMap::new();
        for row in foreign_keys {
            actual.entry(row.get("table_name")).or_default().push(ForeignKey {
                name: row.get("name"),
                columns: row.get("columns"),
                referenced_schema: row.get("referenced_schema"),
                referenced_table: row.get("referenced_table"),
                referenced_columns: row.get("referenced_columns"),
                on_delete: row.get("on_delete"),
                on_update: row.get("on_update"),
                match_type: row.get("match_type"),
                deferrable: row.get("deferrable"),
                initially_deferred: row.get("initially_deferred"),
                validated: row.get("validated"),
            });
        }
        for (name, table) in &self.0 {
            let mut keys = actual.remove(name).unwrap_or_default();
            keys.sort_by(|left, right| left.name.cmp(&right.name));
            if keys != table.foreign_keys {
                return Err(Blocker::table(code, format!("public.{name}")));
            }
        }
        Ok(())
    }

    /// Produce an explicit ownership predicate for a checked source table. The only value
    /// placeholder is $1, the resolved tenant id. Transitive scoped parent paths come solely
    /// from the reviewed manifest.
    pub(super) fn scope(&self, table: &str, alias: &str, depth: usize) -> Result<String, Blocker> {
        let code = "SOURCE_CONTRACT_INVALID";
        if depth > 8 {
            return Err(Blocker::new(code));
        }
        let Some(definition) = self.0.get(table) else {
            return Err(Blocker::new(code));
        };
        let scope = match &definition.ownership {
            Ownership::Tenant => format!("{alias}.id = $1"),
            Ownership::Direct => format!("{alias}.tenant_id = $1"),
            Ownership::Parent { column, table } => {
                let parent_alias = format!("owner_{depth}");
                let predicate = self.scope(table, &parent_alias, depth + 1)?;
                format!(
                    "EXISTS (SELECT 1 FROM public.{} AS {parent_alias} \
                    WHERE {parent_alias}.id = {alias}.{} AND {predicate})",
                    identifier(table),
                    identifier(column)
                )
            }
            Ownership::ConnectedClient => format!(
                "EXISTS (SELECT 1 FROM public.connected_app AS owner \
                WHERE owner.tenant_id = $1 AND owner.client_id = {alias}.client_id)"
            ),
            Ownership::ConnectedClientChild => format!(
                "EXISTS (SELECT 1 FROM public.oauth2_registered_client AS registered \
                JOIN public.connected_app AS owner ON owner.client_id = registered.client_id \
                WHERE registered.id = {alias}.registered_client_id AND owner.tenant_id = $1)"
            ),
            Ownership::Platform => return Err(Blocker::new(code)),
        };
        Ok(scope)
    }

    /// Verify all catalog-declared FK relations from tenant-owned rows to tenant-owned targets.
    /// A matching foreign key to an existing row in another tenant still fails this check.
    pub(super) async fn check_references(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        tenant: &str,
    ) -> Result<(), Blocker> {
        let code = "SOURCE_CROSS_TENANT_REFERENCE";
        for (name, table) in &self.0 {
            if matches!(table.ownership, Ownership::Platform) {
                continue;
            }
            let child_scope = self.scope(name, "child", 0)?;
            for fk in &table.foreign_keys {
                let Some(parent) = self.0.get(&fk.referenced_table) else {
                    return Err(Blocker::new("SOURCE_SCHEMA_DRIFT"));
                };
                if fk.referenced_schema != "public" {
                    return Err(Blocker::new("SOURCE_SCHEMA_DRIFT"));
                }
                if matches!(parent.ownership, Ownership::Platform) {
                    continue;
                }
                let mut parent_scope = self.scope(&fk.referenced_table, "parent", 0)?;
                if name == "environment" && fk.referenced_table == "tenant" && fk.columns == ["sandbox_tenant_id"] {
                    // A linked sandbox is recreated separately; prove it is actually a child of
                    // the selected tenant. Its rows are never selected here.
                    parent_scope = "parent.parent_tenant_id = $1".to_owned();
                }
                let non_null = fk
                    .columns
                    .iter()
                    .map(|column| format!("child.{} IS NOT NULL", identifier(column)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let same_identity = fk
                    .columns
                    .iter()
                    .zip(&fk.referenced_columns)
                    .map(|(left, right)| format!("child.{} = parent.{}", identifier(left), identifier(right)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let sql = format!(
                    "SELECT EXISTS (SELECT 1 FROM public.{} child \
                    WHERE {child_scope} AND ({non_null}) AND NOT EXISTS (SELECT 1 FROM public.{} parent \
                    WHERE ({same_identity}) AND ({parent_scope})))",
                    identifier(name),
                    identifier(&fk.referenced_table)
                );
                let bad: bool = sqlx::QueryBuilder::<Postgres>::new(sql)
                    .build_query_scalar()
                    .bind(tenant)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(|_| Blocker::table("SOURCE_CENSUS_FAILED", format!("public.{name}")))?;
                if bad {
                    return Err(Blocker::table(code, format!("public.{name}")));
                }
            }
        }
        Ok(())
    }
}
