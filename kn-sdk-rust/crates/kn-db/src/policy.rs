//! The one `tenant_isolation` policy text (spec p1/02 → Policy contract; kn-dev spec p9/01 C6).
//!
//! Every tenant table carries one permissive policy, `FOR ALL TO PUBLIC`, whose `USING` and
//! `WITH CHECK` are [`policy_expression`] on its tenant column. The binding is read once per
//! statement: the whole `COALESCE` is one scalar subquery, so Postgres plans it as an init plan
//! and compares the column against a constant. With a second, restrictive policy beside it (spec
//! p9/03), the older form `COALESCE((SELECT kn_pinned_tenant()), current_setting(…))` turned into
//! a per-row `current_setting()` call (spec p9/00's result → C6).
//!
//! This file is a security path: the text is the oracle `testing::check_catalog` compares every
//! table against, and the form [`crate::DdlOp::CreatePolicy`] renders for every user table.

use sqlx::{AssertSqlSafe, Executor as _};

use crate::error::{DbError, Result};
use crate::tenant::{SchemaName, quote_identifier};
use crate::tx::{BINDING, PlatformTx};

/// The policy's name on every tenant table.
pub const POLICY: &str = "tenant_isolation";

/// The contract's policy expression on `column`: `tenant_id` on every tenant table, `id` on the
/// `tenant` table itself.
pub fn policy_expression(column: &str) -> String {
    format!(
        "({column} = (SELECT COALESCE(kn_pinned_tenant(), \
         NULLIF(current_setting('{BINDING}', true), '')::uuid)))"
    )
}

impl PlatformTx<'_> {
    /// Rewrites, in place, every `tenant_isolation` policy on a `tenant_id` table of `schema` that
    /// is not in the contract form (kn-dev spec p9/01 C6: kn-core's step `rewrite-tenant-isolation`,
    /// one tenant data schema per transaction). A policy already in the form is left alone, so a
    /// repeat rewrites nothing. Answers the tables rewritten, in name order.
    pub async fn rewrite_tenant_isolation(&mut self, schema: &SchemaName) -> Result<Vec<String>> {
        let conn = self.raw();
        let contract = crate::ddl::contract_policy(conn)
            .await?
            .ok_or(DbError::Config("kn_pinned_tenant() is missing".into()))?;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_policy p \
             JOIN pg_class c ON c.oid = p.polrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND p.polname = $2 \
               AND EXISTS (SELECT 1 FROM pg_attribute a \
                           WHERE a.attrelid = c.oid AND a.attname = 'tenant_id' AND NOT a.attisdropped) \
               AND (pg_get_expr(p.polqual, p.polrelid) IS DISTINCT FROM $3 \
                    OR pg_get_expr(p.polwithcheck, p.polrelid) IS DISTINCT FROM $3) \
             ORDER BY c.relname",
        )
        .bind(schema.as_str())
        .bind(POLICY)
        .bind(&contract)
        .fetch_all(&mut *conn)
        .await?;
        let expression = policy_expression("tenant_id");
        for table in &tables {
            let statement = format!(
                "ALTER POLICY {POLICY} ON {}.{} USING {expression} WITH CHECK {expression}",
                quote_identifier(schema.as_str()),
                quote_identifier(table)
            );
            conn.execute(AssertSqlSafe(statement)).await?;
        }
        Ok(tables)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p9/01 C6: one init plan, the pinned tenant first, then the binding.
    #[test]
    fn policy_is_one_init_plan() {
        assert_eq!(
            policy_expression("tenant_id"),
            "(tenant_id = (SELECT COALESCE(kn_pinned_tenant(), \
             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))"
        );
        assert_eq!(
            policy_expression("id"),
            "(id = (SELECT COALESCE(kn_pinned_tenant(), \
             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))"
        );
    }
}
